//! SV-2: describe how `Services.yaml` entries convert to PHP attributes.

use crate::services::{ServiceTag, ServicesScan};
use std::ops::Range;

/// Attribute that replaces a YAML registration.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AttributeKind {
    /// `#[AsEventListener(...)]` replaces tag `event.listener`.
    AsEventListener,
    /// `#[AsCommand(...)]` replaces tag `console.command`.
    AsCommand,
    /// `#[AsMessageHandler]` replaces tag `messenger.message_handler`.
    AsMessageHandler,
    /// `#[AsController]` replaces tag `backend.controller`.
    AsController,
    /// `#[Autoconfigure(public: true)]` replaces `public: true`.
    AutoconfigurePublic,
}

/// One possible YAML to attribute conversion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AttributeConversion {
    /// Which attribute.
    pub kind: AttributeKind,
    /// Ready-to-insert attribute text, for example `#[AsEventListener(identifier: 'x')]`.
    pub attribute: String,
    /// Fully qualified class to import with `use`.
    pub import: String,
    /// Class that receives the attribute.
    pub target_class: String,
    /// YAML byte range to replace with `replace_with`: the tag item, the whole `tags:` block when
    /// it is the only tag, the `public:` line, or the entry's body when nothing else would remain
    /// in it (then `replace_with` is ` ~`, so the service definition stays).
    pub remove: Range<usize>,
    /// Text that replaces `remove`.
    pub replace_with: &'static str,
    /// Minimum TYPO3 major that supports the attribute.
    pub min_typo3_major: u32,
}

impl AttributeKind {
    /// Whether a class may carry the attribute more than once (`\Attribute::IS_REPEATABLE`, read
    /// in Symfony 7 and TYPO3 14). A second non-repeatable one makes reflection throw.
    pub fn repeatable(self) -> bool {
        !matches!(self, AttributeKind::AsCommand | AttributeKind::AsController)
    }
}

impl AttributeConversion {
    /// True when the attribute is supported by the given TYPO3 major.
    pub fn applies_to(&self, major: u32) -> bool {
        major >= self.min_typo3_major
    }
}

/// Lists the conversions for a scanned `Services.yaml`.
/// An entry converts only when `autoconfigure: true` is in effect for it (entry level, else `_defaults`).
/// A tag with a property the attribute cannot express is left alone.
pub fn conversions(scan: &ServicesScan) -> Vec<AttributeConversion> {
    let mut out = Vec::new();
    for e in &scan.entries {
        if e.is_resource_block || !e.autoconfigure.unwrap_or(scan.defaults_autoconfigure) {
            continue;
        }
        let target = e.class.clone().unwrap_or_else(|| e.id.clone());
        // Moving the only key of the entry leaves the bare definition `Id: ~`: the attribute
        // configures a registered service, it does not register the class, and no resource
        // glob may cover it (review of l0ng-ai/openidea-plugins#448). Line breaks stay as they are.
        let sole = |block: &Range<usize>| {
            if e.key_count <= 1 {
                (e.key_end..e.content_end, " ~")
            } else {
                (block.clone(), "")
            }
        };
        for tag in &e.tags {
            let Some((kind, attribute, import, min)) = tag_attribute(tag) else {
                continue;
            };
            let (remove, replace_with) = match (e.tags.len(), &e.tags_range) {
                (1, Some(r)) => sole(r),
                _ => (tag.range.clone(), ""),
            };
            out.push(AttributeConversion {
                kind,
                attribute,
                import: import.to_string(),
                target_class: target.clone(),
                remove,
                replace_with,
                min_typo3_major: min,
            });
        }
        if let (Some(true), Some(r)) = (e.public, &e.public_range) {
            let (remove, replace_with) = sole(r);
            out.push(AttributeConversion {
                kind: AttributeKind::AutoconfigurePublic,
                attribute: "#[Autoconfigure(public: true)]".to_string(),
                import: "Symfony\\Component\\DependencyInjection\\Attribute\\Autoconfigure"
                    .to_string(),
                target_class: target,
                remove,
                replace_with,
                min_typo3_major: 12,
            });
        }
    }
    out
}

/// How a tag property is written in the attribute.
enum Val {
    Str,
    Class,
    Raw,
}

/// Maps a tag to `(kind, attribute text, import, min major)`; `None` when it has no
/// attribute form or carries a property the attribute cannot express.
// shortcut: minimum majors for AsCommand, AsMessageHandler and Autoconfigure (12) are not
// verified against the TYPO3 changelog; AsEventListener and AsController (13) follow the brief.
fn tag_attribute(tag: &ServiceTag) -> Option<(AttributeKind, String, &'static str, u32)> {
    use Val::*;
    let (kind, name, import, min, allowed): (_, _, _, _, &[(&str, &str, Val)]) =
        match tag.name.as_str() {
            "event.listener" => (
                AttributeKind::AsEventListener,
                "AsEventListener",
                "TYPO3\\CMS\\Core\\Attribute\\AsEventListener",
                13,
                &[
                    ("identifier", "identifier", Str),
                    ("event", "event", Class),
                    ("method", "method", Str),
                    ("before", "before", Str),
                    ("after", "after", Str),
                ],
            ),
            "console.command" => (
                AttributeKind::AsCommand,
                "AsCommand",
                "Symfony\\Component\\Console\\Attribute\\AsCommand",
                12,
                &[
                    ("command", "name", Str),
                    ("description", "description", Str),
                ],
            ),
            "messenger.message_handler" => (
                AttributeKind::AsMessageHandler,
                "AsMessageHandler",
                "Symfony\\Component\\Messenger\\Attribute\\AsMessageHandler",
                12,
                &[
                    ("bus", "bus", Str),
                    ("method", "method", Str),
                    ("handles", "handles", Class),
                    ("from_transport", "fromTransport", Str),
                    ("priority", "priority", Raw),
                ],
            ),
            "backend.controller" => (
                AttributeKind::AsController,
                "AsController",
                "TYPO3\\CMS\\Backend\\Attribute\\AsController",
                13,
                &[],
            ),
            _ => return None,
        };
    let mut args = Vec::new();
    for (key, value) in tag.props.iter().filter(|(k, _)| k != "name") {
        let (_, php, v) = allowed.iter().find(|(k, _, _)| k == key)?;
        args.push(format!(
            "{php}: {}",
            match v {
                Str => format!("'{}'", value.replace('\\', "\\\\").replace('\'', "\\'")),
                Class => format!("\\{}::class", value.trim_start_matches('\\')),
                Raw => value.clone(),
            }
        ));
    }
    // Fixed argument order, as in the TYPO3 documentation.
    let order = |a: &String| {
        allowed
            .iter()
            .position(|(_, p, _)| a.starts_with(&format!("{p}:")))
    };
    args.sort_by_key(order);
    let attribute = if args.is_empty() {
        format!("#[{name}]")
    } else {
        format!("#[{name}({})]", args.join(", "))
    };
    // `command` is required for AsCommand.
    if kind == AttributeKind::AsCommand && !tag.props.iter().any(|(k, _)| k == "command") {
        return None;
    }
    Some((kind, attribute, import, min))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::services::scan_services;

    fn conv(yaml: &str) -> Vec<AttributeConversion> {
        conversions(&scan_services(yaml))
    }

    fn removed(yaml: &str, c: &AttributeConversion) -> String {
        let mut s = yaml.to_string();
        s.replace_range(c.remove.clone(), c.replace_with);
        s
    }

    /// Review of PR l0ng-ai/openidea-plugins#448: an explicitly registered class with no
    /// resource glob. Symfony's attribute configures a registered definition; it does not
    /// register the class, so the definition must stay.
    const ONLY_TAG: &str = "\
services:
  _defaults:
    autowire: true
    autoconfigure: true
  V\\E\\Listener:
    tags:
      - { name: event.listener, identifier: 'e/listener' }
";

    #[test]
    fn sv2_moving_the_only_tag_keeps_the_bare_service_definition() {
        let c = conv(ONLY_TAG);
        assert_eq!(c.len(), 1);
        assert_eq!(
            removed(ONLY_TAG, &c[0]),
            "services:\n  _defaults:\n    autowire: true\n    autoconfigure: true\n  V\\E\\Listener: ~\n"
        );
        // Windows line endings are kept, and so is an entry at the end without a newline.
        let crlf = ONLY_TAG.replace('\n', "\r\n");
        assert!(removed(&crlf, &conv(&crlf)[0]).ends_with("  V\\E\\Listener: ~\r\n"));
        let no_eol = ONLY_TAG.trim_end();
        assert!(removed(no_eol, &conv(no_eol)[0]).ends_with("  V\\E\\Listener: ~"));
    }

    #[test]
    fn sv2_moving_public_when_it_is_the_only_key_keeps_the_definition() {
        let y = "services:\n  _defaults:\n    autoconfigure: true\n  A\\P:\n    public: true\n";
        let c = conv(y);
        assert_eq!(c[0].kind, AttributeKind::AutoconfigurePublic);
        assert!(removed(y, &c[0]).ends_with("  A\\P: ~\n"));
    }

    const LISTENER: &str = "\
services:
  _defaults:
    autoconfigure: true
  A\\L:
    tags:
      - name: event.listener
        identifier: 'a/l'
        event: A\\Event
        method: handle
  A\\Keep:
    arguments: ['@x']
";

    #[test]
    fn sv2_event_listener() {
        let c = conv(LISTENER);
        assert_eq!(c.len(), 1);
        assert_eq!(c[0].kind, AttributeKind::AsEventListener);
        assert_eq!(
            c[0].attribute,
            "#[AsEventListener(identifier: 'a/l', event: \\A\\Event::class, method: 'handle')]"
        );
        assert_eq!(c[0].import, "TYPO3\\CMS\\Core\\Attribute\\AsEventListener");
        assert_eq!(c[0].target_class, "A\\L");
        assert_eq!(c[0].min_typo3_major, 13);
        assert!(!c[0].applies_to(12) && c[0].applies_to(13) && c[0].applies_to(14));
        // sole tag and nothing else in the entry: the bare definition stays
        assert_eq!(
            removed(LISTENER, &c[0]),
            "services:\n  _defaults:\n    autoconfigure: true\n  A\\L: ~\n  A\\Keep:\n    arguments: ['@x']\n"
        );
    }

    #[test]
    fn sv2_only_tag_removed_when_entry_has_other_keys() {
        let y = "services:\n  _defaults:\n    autoconfigure: true\n  A\\L:\n    arguments: ['@x']\n    tags:\n      - name: event.listener\n  A\\Z:\n    public: true\n";
        let c = conv(y);
        let l = c
            .iter()
            .find(|c| c.kind == AttributeKind::AsEventListener)
            .unwrap();
        assert_eq!(l.attribute, "#[AsEventListener]");
        assert_eq!(
            removed(y, l),
            "services:\n  _defaults:\n    autoconfigure: true\n  A\\L:\n    arguments: ['@x']\n  A\\Z:\n    public: true\n"
        );
    }

    #[test]
    fn sv2_one_of_several_tags() {
        let y = "services:\n  _defaults:\n    autoconfigure: true\n  A\\L:\n    tags:\n      - name: event.listener\n        event: A\\E1\n      - name: event.listener\n        event: A\\E2\n";
        let c = conv(y);
        assert_eq!(c.len(), 2);
        assert_eq!(
            removed(y, &c[0]),
            "services:\n  _defaults:\n    autoconfigure: true\n  A\\L:\n    tags:\n      - name: event.listener\n        event: A\\E2\n"
        );
    }

    #[test]
    fn sv2_command_handler_controller_public() {
        let y = "services:\n  _defaults:\n    autoconfigure: true\n  A\\C:\n    tags:\n      - { name: console.command, command: 'app:run' }\n  A\\H:\n    tags:\n      - name: messenger.message_handler\n        bus: default\n  A\\B:\n    tags: ['backend.controller']\n  A\\P:\n    public: true\n    arguments: ['@y']\n";
        let c = conv(y);
        let kinds: Vec<_> = c.iter().map(|c| c.kind).collect();
        assert_eq!(
            kinds,
            vec![
                AttributeKind::AsCommand,
                AttributeKind::AsMessageHandler,
                AttributeKind::AsController,
                AttributeKind::AutoconfigurePublic
            ]
        );
        assert_eq!(c[0].attribute, "#[AsCommand(name: 'app:run')]");
        assert_eq!(
            c[0].import,
            "Symfony\\Component\\Console\\Attribute\\AsCommand"
        );
        assert_eq!(c[1].attribute, "#[AsMessageHandler(bus: 'default')]");
        assert_eq!(c[2].attribute, "#[AsController]");
        assert_eq!(c[2].min_typo3_major, 13);
        assert_eq!(c[3].attribute, "#[Autoconfigure(public: true)]");
        assert_eq!(
            c[3].import,
            "Symfony\\Component\\DependencyInjection\\Attribute\\Autoconfigure"
        );
        assert_eq!(c[3].target_class, "A\\P");
        assert_eq!(removed(y, &c[3]), y.replace("    public: true\n", ""));
    }

    #[test]
    fn sv2_class_value_is_target() {
        let y = "services:\n  _defaults:\n    autoconfigure: true\n  my.id:\n    class: A\\Real\n    tags:\n      - name: backend.controller\n";
        assert_eq!(conv(y)[0].target_class, "A\\Real");
    }

    #[test]
    fn sv2_requires_autoconfigure() {
        let y = "services:\n  A\\L:\n    tags:\n      - name: event.listener\n";
        assert!(conv(y).is_empty());
        let y2 = "services:\n  _defaults:\n    autoconfigure: true\n  A\\L:\n    autoconfigure: false\n    tags:\n      - name: event.listener\n";
        assert!(conv(y2).is_empty());
        let y3 = "services:\n  A\\L:\n    autoconfigure: true\n    tags:\n      - name: event.listener\n";
        assert_eq!(conv(y3).len(), 1);
    }

    #[test]
    fn sv2_leaves_unexpressible_and_unrelated() {
        let y = "services:\n  _defaults:\n    autoconfigure: true\n  A\\C:\n    tags:\n      - name: console.command\n        command: 'a:b'\n        schedulable: false\n  A\\T:\n    tags:\n      - name: other.tag\n  A\\R\\:\n    resource: '../x'\n    public: true\n";
        assert!(conv(y).is_empty());
    }
}
