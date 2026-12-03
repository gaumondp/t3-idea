//! Services.yaml glue: navigation (SV-1), YAML to attribute refactoring (SV-2), registration
//! gutter markers (SV-3) and PHP conformance checks (CF-1, CF-2).
//!
//! Limits (`shortcut:`):
//! - the per-project index (extension PSR-4 maps and scanned `Services.yaml` files) is cached by
//!   `Project::generation`; unsaved edits of other files show up after the next generation bump;
//! - PHP files are read with line based text scans, not a PHP parser: the first `class` line of a
//!   file is its class, `use` imports are never aliased;
//! - `resource:` / `exclude:` globs support `*`, `**`, `?` and one level of `{a,b}`; a glob value
//!   navigates to its non-glob folder, not to the first matching file.
//!
//! Not wired yet: the coordinator adds the trait impls and the `plugin.toml` providers.

use std::cell::OnceCell;
use std::rc::Rc;

use openidea_plugin::host::{self, Project};
use openidea_plugin::language_features::Document;
use openidea_plugin::providers::{CodeAction, LineMarker};
use openidea_plugin::{Diagnostic, Location, Position, Range, Severity, TextEdit, text};
use t3idea_project::attributes::{AttributeConversion, conversions};
use t3idea_project::checks::{CheckCode, check_path, check_php};
use t3idea_project::composer::{Psr4Namespace, parse_composer};
use t3idea_project::services::{ServiceItemKind, ServicesScan, scan_services};

use crate::ext::cached_extensions;

/// TYPO3 major assumed when an extension declares no usable core constraint: the `target`
/// setting, else 13. (A declared constraint wins over the setting.)
fn default_major() -> u32 {
    crate::settings::target_major().unwrap_or(13)
}

/// One TYPO3 extension of the project.
struct ExtInfo {
    root: String,
    psr4: Vec<Psr4Namespace>,
    majors: Vec<u32>,
}

impl ExtInfo {
    /// Lowest supported major: an attribute must work on every major the extension supports.
    fn min_major(&self) -> u32 {
        self.majors
            .iter()
            .copied()
            .min()
            .unwrap_or_else(default_major)
    }

    /// Highest supported major: code checks follow the newest release the extension targets.
    fn max_major(&self) -> u32 {
        self.majors
            .iter()
            .copied()
            .max()
            .unwrap_or_else(default_major)
    }
}

/// One scanned `Services.yaml` of the project.
struct YamlFile {
    path: String,
    dir: String,
    text: String,
    scan: ServicesScan,
}

/// Extensions of a project, plus (lazily) every scanned `Services.yaml`.
struct Index {
    exts: Vec<ExtInfo>,
    yamls: OnceCell<Vec<YamlFile>>,
}

impl Index {
    fn build(project: &Project) -> Option<Index> {
        let map = cached_extensions(project).ok()?;
        let exts = map
            .keys()
            .into_iter()
            .filter_map(|key| {
                let root = map.root_of(key)?.to_string();
                let info = project
                    .read_file(&format!("{root}/composer.json"))
                    .ok()
                    .and_then(|t| parse_composer(&t).ok())?;
                Some(ExtInfo {
                    root,
                    psr4: info.psr4,
                    majors: info.supported_majors,
                })
            })
            .collect();
        let index = Index {
            exts,
            yamls: OnceCell::new(),
        };
        // Scanned now, in the background build, so no editor call ever reads them.
        index.yamls(project);
        Some(index)
    }

    /// The extension whose root contains `path` (the deepest one).
    fn ext_of(&self, path: &str) -> Option<&ExtInfo> {
        self.exts
            .iter()
            .filter(|e| path.starts_with(&format!("{}/", e.root)))
            .max_by_key(|e| e.root.len())
    }

    /// Every `Services.yaml` of the project, scanned once per index.
    fn yamls(&self, project: &Project) -> &[YamlFile] {
        self.yamls.get_or_init(|| {
            let paths = crate::index::find(project, "**/Configuration/Services.yaml", 2000);
            paths
                .into_iter()
                .filter_map(|path| {
                    let text = project.read_file(&path).ok()?;
                    let dir = path.rsplit_once('/')?.0.to_string();
                    Some(YamlFile {
                        scan: scan_services(&text),
                        text,
                        path,
                        dir,
                    })
                })
                .collect()
        })
    }

    /// Existing PHP files for a fully qualified class name, through the PSR-4 maps.
    fn class_files(&self, project: &Project, class: &str) -> Vec<String> {
        let class = class.trim_start_matches('\\');
        let mut out = Vec::new();
        for ext in &self.exts {
            for ns in &ext.psr4 {
                let Some(rel) = class.strip_prefix(ns.prefix.as_str()) else {
                    continue;
                };
                let dir = ns.dir.trim_start_matches("./").trim_end_matches('/');
                let base = if dir.is_empty() {
                    ext.root.clone()
                } else {
                    format!("{}/{dir}", ext.root)
                };
                let path = format!("{base}/{}.php", rel.replace('\\', "/"));
                if crate::index::contains(project, &path) && !out.contains(&path) {
                    out.push(path);
                }
            }
        }
        out
    }
}

/// Index of the project of `path`, cached per project root and `Project::generation`. An editor
/// call gets the cached index, possibly stale, or `None` (see `crate::index`).
fn cached_index(path: &str) -> Option<(Project, Rc<Index>)> {
    let project = host::project_of(path)?;
    let index = crate::index::cached("services", &project, Index::build)?;
    Some((project, index))
}

/// Builds the index of `project` (background only).
pub fn warm(project: &Project) {
    crate::index::cached("services", project, Index::build);
}

fn is_services_yaml(doc: &Document) -> bool {
    doc.language == "yaml"
        && (doc.path.ends_with("/Configuration/Services.yaml")
            || doc.path == "Configuration/Services.yaml")
}

/// PHP files of a fully qualified class name in the project of `path`, through the PSR-4 maps of
/// its extensions (shared with TypoScript navigation, TS-9).
pub fn class_files_for(path: &str, class: &str) -> Vec<String> {
    cached_index(path)
        .map(|(project, index)| index.class_files(&project, class))
        .unwrap_or_default()
}

/// SV-1: where Go to Declaration leads from a `Services.yaml` position: a class name goes to its
/// PHP file (PSR-4 maps of the project's extensions), a `resource:` / `exclude:` value to its folder.
pub fn definition_at(doc: &Document, at: Position) -> Vec<Location> {
    if !is_services_yaml(doc) {
        return Vec::new();
    }
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let scan = scan_services(&doc.text);
    let Some(item) = scan
        .items
        .iter()
        .find(|i| i.range.start <= offset && offset <= i.range.end)
    else {
        return Vec::new();
    };
    let Some((project, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    let to_location = |path: String| Location {
        path,
        range: Range::default(),
    };
    match item.kind {
        ServiceItemKind::ServiceId
        | ServiceItemKind::ClassValue
        | ServiceItemKind::ServiceRef
        | ServiceItemKind::AliasTarget => index
            .class_files(&project, &item.text)
            .into_iter()
            .map(to_location)
            .collect(),
        ServiceItemKind::ResourcePath | ServiceItemKind::ExcludePath => {
            let dir = doc.path.rsplit_once('/').map_or("", |p| p.0);
            let folder = glob_folder(&normalize(&format!("{dir}/{}", item.text)));
            if project.exists(&folder).unwrap_or(false) {
                vec![to_location(folder)]
            } else {
                Vec::new()
            }
        }
        ServiceItemKind::ResourceBlock | ServiceItemKind::TagMethod => Vec::new(),
    }
}

/// SV-2: "Move to #[...] attribute" for the entry under the selection.
pub fn code_actions(doc: &Document, selection: Range) -> Vec<CodeAction> {
    if !is_services_yaml(doc) {
        return Vec::new();
    }
    let (Some(start), Some(end)) = (
        text::offset(&doc.text, selection.start),
        text::offset(&doc.text, selection.end),
    ) else {
        return Vec::new();
    };
    let scan = scan_services(&doc.text);
    let Some((project, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    let major = index
        .ext_of(&doc.path)
        .map_or_else(default_major, ExtInfo::min_major);
    let all = conversions(&scan);
    let mut out = Vec::new();
    for entry in &scan.entries {
        if end < entry.range.start || start > entry.range.end {
            continue;
        }
        let target = entry.class.as_deref().unwrap_or(&entry.id);
        for conv in all
            .iter()
            .filter(|c| c.target_class == target && c.applies_to(major))
        {
            if let Some(a) = build_action(doc, &project, &index, conv) {
                out.push(a);
            }
        }
    }
    out
}

fn build_action(
    doc: &Document,
    project: &Project,
    index: &Index,
    conv: &AttributeConversion,
) -> Option<CodeAction> {
    let php_path = index
        .class_files(project, &conv.target_class)
        .into_iter()
        .next()?;
    let php = project.read_file(&php_path).ok()?;
    let php_edits = php_edits(&php, conv)?;
    let remove = TextEdit {
        range: Range::new(
            text::position(&doc.text, conv.remove.start),
            text::position(&doc.text, conv.remove.end),
        ),
        text: conv.replace_with.to_string(),
    };
    let name = conv
        .attribute
        .trim_start_matches("#[")
        .split(['(', ']'])
        .next()
        .unwrap_or("");
    Some(CodeAction {
        title: format!("Move to #[{name}] attribute"),
        kind: Some("refactor".into()),
        preferred: false,
        edits: vec![(doc.path.clone(), vec![remove]), (php_path, php_edits)],
        data: None,
    })
}

/// Edits of the PHP class file: the `use` import and the attribute line above the class.
fn php_edits(php: &str, conv: &AttributeConversion) -> Option<Vec<TextEdit>> {
    let short = conv.target_class.rsplit('\\').next()?;
    let class_line = class_decls(php).into_iter().find(|(n, _)| n == short)?.1;
    // shortcut: looks at the whole file, which holds one class in TYPO3 extensions; scope it to
    // the class's attribute block if files with several classes need the move.
    let name = conv.import.rsplit('\\').next()?;
    let present = [
        format!("#[{name}"),
        format!("\\{name}("),
        format!("\\{name}]"),
    ]
    .iter()
    .any(|needle| php.contains(needle.as_str()));
    if present && !conv.kind.repeatable() {
        return None;
    }
    let insert = |at: usize, s: String| TextEdit {
        range: Range::new(text::position(php, at), text::position(php, at)),
        text: s,
    };
    let mut edits = vec![insert(class_line, format!("{}\n", conv.attribute))];
    let use_line = format!("use {};", conv.import);
    if !php.lines().any(|l| l.trim() == use_line) {
        let mut last_use = None;
        let mut namespace = None;
        let mut off = 0;
        for line in php.split_inclusive('\n') {
            let t = line.trim_start();
            if off >= class_line {
                break;
            }
            if t.starts_with("use ") && t.trim_end().ends_with(';') {
                last_use = Some(off + line.len());
            } else if t.starts_with("namespace ") && t.trim_end().ends_with(';') {
                namespace = Some(off + line.len());
            }
            off += line.len();
        }
        edits.push(match (last_use, namespace) {
            (Some(at), _) => insert(at, format!("{use_line}\n")),
            (None, Some(at)) => insert(at, format!("\n{use_line}\n")),
            (None, None) => return None,
        });
    }
    edits.sort_by_key(|e| std::cmp::Reverse((e.range.start.line, e.range.start.character)));
    Some(edits)
}

/// `(class name, byte offset of the line start)` of every `class` declaration line.
fn class_decls(php: &str) -> Vec<(String, usize)> {
    let mut out = Vec::new();
    let mut off = 0;
    for line in php.split_inclusive('\n') {
        let mut rest = line.trim_start();
        while let Some(r) = ["final ", "abstract ", "readonly "]
            .iter()
            .find_map(|m| rest.strip_prefix(m))
        {
            rest = r.trim_start();
        }
        if let Some(r) = rest.strip_prefix("class ") {
            let name: String = r
                .trim_start()
                .chars()
                .take_while(|c| c.is_alphanumeric() || *c == '_')
                .collect();
            if !name.is_empty() {
                out.push((name, off));
            }
        }
        off += line.len();
    }
    out
}

/// Fully qualified name and class line (0-based) of the first class in a PHP text.
fn php_class(php: &str) -> Option<(String, u32)> {
    let (name, at) = class_decls(php).into_iter().next()?;
    let namespace = php.lines().find_map(|l| {
        let t = l.trim();
        t.strip_prefix("namespace ")?
            .strip_suffix(';')
            .map(|n| n.trim().to_string())
    });
    let fqn = match namespace {
        Some(ns) => format!("{ns}\\{name}"),
        None => name,
    };
    Some((fqn, text::position(php, at).line))
}

/// SV-3: a gutter marker on the class line when `Services.yaml` registers the class.
pub fn line_markers(doc: &Document) -> Vec<LineMarker> {
    if doc.language != "php" {
        return Vec::new();
    }
    let Some((fqn, line)) = php_class(&doc.text) else {
        return Vec::new();
    };
    let Some((project, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    let mut found: Vec<(bool, String, Location)> = Vec::new();
    for y in index.yamls(&project) {
        for e in &y.scan.entries {
            let at = Location {
                path: y.path.clone(),
                range: line_range(&y.text, &e.id_range),
            };
            if e.is_resource_block {
                if let Some(res) = autodiscovery(y, e, &fqn, &doc.path) {
                    found.push((
                        false,
                        format!("Autodiscovered through resource '{res}'"),
                        at,
                    ));
                }
            } else if e.class.as_deref().unwrap_or(&e.id).trim_start_matches('\\') == fqn
                || e.id.trim_start_matches('\\') == fqn
            {
                let mut parts = vec![format!("Registered as service '{}'", e.id)];
                let tags: Vec<&str> = e.tags.iter().map(|t| t.name.as_str()).collect();
                if !tags.is_empty() {
                    parts.push(format!("tags: {}", tags.join(", ")));
                }
                if e.public == Some(true) {
                    parts.push("public".into());
                }
                found.push((true, parts.join(", "), at));
            }
        }
    }
    found.sort_by_key(|f| !f.0);
    let Some((_, tooltip, target)) = found.first().cloned() else {
        return Vec::new();
    };
    let more = found.len() - 1;
    vec![LineMarker {
        line,
        icon: Some("navigate".into()),
        tooltip: if more > 0 {
            format!("{tooltip} (+{more} more)")
        } else {
            tooltip
        },
        target: Some(target),
    }]
}

fn line_range(text_: &str, r: &std::ops::Range<usize>) -> Range {
    Range::new(text::position(text_, r.start), text::position(text_, r.end))
}

/// The `resource:` pattern through which a resource block entry reaches `php_path` as `fqn`.
fn autodiscovery(
    y: &YamlFile,
    entry: &t3idea_project::services::ServiceEntry,
    fqn: &str,
    php_path: &str,
) -> Option<String> {
    if !fqn.starts_with(entry.id.trim_start_matches('\\')) {
        return None;
    }
    let value = |kind| {
        y.scan
            .items
            .iter()
            .filter(move |i| i.kind == kind && entry.range.contains(&i.range.start))
            .map(|i| normalize(&format!("{}/{}", y.dir, i.text)))
    };
    let reaches = |pattern: &str| {
        let pattern = pattern.trim_end_matches('/');
        let mut path = php_path;
        loop {
            if glob_match(pattern, path) {
                return true;
            }
            match path.rsplit_once('/') {
                Some((parent, _)) if !parent.is_empty() => path = parent,
                _ => return false,
            }
        }
    };
    let resource = value(ServiceItemKind::ResourcePath).find(|p| reaches(p))?;
    if value(ServiceItemKind::ExcludePath).any(|p| reaches(&p)) {
        return None;
    }
    Some(resource)
}

/// Highest TYPO3 major the extension containing `path` supports (13 when it declares none),
/// `None` outside an extension.
pub(crate) fn target_major(path: &str) -> Option<u32> {
    let (_, index) = cached_index(path)?;
    index.ext_of(path).map(ExtInfo::max_major)
}

/// CF-1 / CF-2: PHP checks of `t3idea_project::checks` for files inside an extension.
pub fn diagnostics(doc: &Document) -> Vec<Diagnostic> {
    if doc.language != "php" || !crate::settings::conformance_enabled() {
        return Vec::new();
    }
    let Some((_, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    let Some(ext) = index.ext_of(&doc.path) else {
        return Vec::new();
    };
    let rel = &doc.path[ext.root.len() + 1..];
    // Resources/ only holds bundled third-party PHP (libraries, fonts, mail templates).
    if rel.starts_with("Resources/") {
        return Vec::new();
    }
    let config_file = rel.starts_with("Configuration/")
        || matches!(
            rel,
            "ext_emconf.php" | "ext_localconf.php" | "ext_tables.php"
        );
    let tests = rel.starts_with("Tests/");
    // The 14 parent names do not exist in 13: a 13 + 14 extension must keep the old ones.
    let supports_13 = ext.majors.contains(&13);
    let major = ext.max_major();
    let mut findings = check_php(&doc.text, major);
    findings.extend(check_path(rel, &doc.text, major));
    findings
        .into_iter()
        .filter(|f| match f.code {
            CheckCode::MissingStrictTypes => !config_file,
            CheckCode::ModuleParent => !supports_13,
            _ => !tests,
        })
        .map(|f| {
            let severity = match f.code {
                CheckCode::ModuleParent => Severity::Info,
                _ => Severity::Warning,
            };
            let mut d = Diagnostic::new(line_range(&doc.text, &f.range), severity, f.message)
                .code(f.code.as_str());
            d.deprecated = f.code != CheckCode::MissingStrictTypes;
            d
        })
        .collect()
}

/// Resolves `.` and `..` segments of a slash separated path.
fn normalize(path: &str) -> String {
    let mut parts: Vec<&str> = Vec::new();
    for seg in path.split('/') {
        match seg {
            "." => {}
            ".." if parts.len() > 1 => {
                parts.pop();
            }
            ".." => {}
            s => parts.push(s),
        }
    }
    parts.join("/")
}

/// The part of a path before the first segment that holds a glob character.
fn glob_folder(path: &str) -> String {
    let parts: Vec<&str> = path
        .split('/')
        .take_while(|s| !s.contains(['*', '?', '{', '[']))
        .collect();
    parts.join("/")
}

/// Matches `path` against a glob: `*` and `?` stay inside a segment, `**` crosses segments,
/// `{a,b}` offers alternatives (one level, no nesting).
fn glob_match(pattern: &str, path: &str) -> bool {
    expand_braces(pattern)
        .iter()
        .any(|p| glob_rec(p.as_bytes(), path.as_bytes()))
}

fn expand_braces(p: &str) -> Vec<String> {
    let Some(open) = p.find('{') else {
        return vec![p.to_string()];
    };
    let Some(close) = p[open..].find('}').map(|c| c + open) else {
        return vec![p.to_string()];
    };
    p[open + 1..close]
        .split(',')
        .flat_map(|alt| expand_braces(&format!("{}{alt}{}", &p[..open], &p[close + 1..])))
        .collect()
}

fn glob_rec(p: &[u8], s: &[u8]) -> bool {
    match p {
        [] => s.is_empty(),
        [b'*', b'*', rest @ ..] => {
            let after_slash = rest.strip_prefix(b"/");
            (0..=s.len()).any(|i| {
                glob_rec(rest, &s[i..]) || after_slash.is_some_and(|r| glob_rec(r, &s[i..]))
            })
        }
        [b'*', rest @ ..] => {
            let run = s.iter().take_while(|&&c| c != b'/').count();
            (0..=run).any(|i| glob_rec(rest, &s[i..]))
        }
        [b'?', rest @ ..] => s.first().is_some_and(|&c| c != b'/') && glob_rec(rest, &s[1..]),
        [c, rest @ ..] => s.first() == Some(c) && glob_rec(rest, &s[1..]),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::ext::cached_extensions;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::text;
    use t3idea_project::services::scan_services;

    const COMPOSER: &str = r#"{"name":"v/my-ext","type":"typo3-cms-extension","require":{"typo3/cms-core":"^13.4"},"autoload":{"psr-4":{"Vendor\\MyExt\\":"Classes/"}},"extra":{"typo3/cms":{"extension-key":"my_ext"}}}"#;
    const ROOT: &str = "/p/packages/my_ext";
    const YAML_PATH: &str = "/p/packages/my_ext/Configuration/Services.yaml";
    const YAML: &str = r#"services:
  _defaults:
    autoconfigure: true
  Vendor\MyExt\:
    resource: '../Classes/*'
    exclude: '../Classes/Domain/Model/*'
  Vendor\MyExt\Listener\Foo:
    tags:
      - name: event.listener
        identifier: 'my/foo'
        event: Vendor\MyExt\Event\Bar
  Vendor\MyExt\Service\Alias:
    alias: Vendor\MyExt\Service\Baz
    class: Vendor\MyExt\Service\Baz
    arguments: ['@Vendor\MyExt\Service\Baz']
"#;
    const FOO_PHP: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace Vendor\\MyExt\\Listener;\n\nuse Foo\\Bar;\n\n/** Docs. */\nfinal class Foo\n{\n}\n";

    fn setup() -> MockHost {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file(&format!("{ROOT}/composer.json"), COMPOSER);
        mock.add_file(YAML_PATH, YAML);
        mock.add_file(&format!("{ROOT}/Classes/Listener/Foo.php"), FOO_PHP);
        mock.add_file(
            &format!("{ROOT}/Classes/Service/Baz.php"),
            "<?php\nnamespace Vendor\\MyExt\\Service;\nclass Baz {}\n",
        );
        mock.add_dir(&format!("{ROOT}/Classes"));
        mock.add_dir(&format!("{ROOT}/Classes/Domain/Model"));
        mock.add_file(
            &format!("{ROOT}/Classes/Domain/Model/Item.php"),
            "<?php\nnamespace Vendor\\MyExt\\Domain\\Model;\nclass Item {}\n",
        );
        mock
    }

    fn yaml_doc(text: &str) -> Document {
        Document {
            path: YAML_PATH.into(),
            language: "yaml".into(),
            version: 1,
            text: text.into(),
        }
    }

    fn php_doc(path: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: "php".into(),
            version: 1,
            text: text.into(),
        }
    }

    /// Position `delta` bytes into the first occurrence of `needle` after `after`.
    fn pos(text: &str, after: &str, needle: &str, delta: usize) -> Position {
        let base = text.find(after).expect("after");
        let at = base + text[base..].find(needle).expect("needle") + delta;
        text::position(text, at)
    }

    fn apply(text: &str, edits: &[TextEdit]) -> String {
        let mut spans: Vec<(usize, usize, &str)> = edits
            .iter()
            .map(|e| {
                (
                    text::offset(text, e.range.start).unwrap(),
                    text::offset(text, e.range.end).unwrap(),
                    e.text.as_str(),
                )
            })
            .collect();
        spans.sort_by_key(|s| std::cmp::Reverse(s.0));
        let mut out = text.to_string();
        for (s, e, t) in spans {
            out.replace_range(s..e, t);
        }
        out
    }

    #[test]
    fn sv1_service_id_goes_to_the_php_file() {
        let _m = setup();
        let at = pos(YAML, "Vendor\\MyExt\\Listener\\Foo:", "Foo", 1);
        let got = definition_at(&yaml_doc(YAML), at);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, format!("{ROOT}/Classes/Listener/Foo.php"));
    }

    #[test]
    fn sv1_class_value_reference_and_alias_target_resolve() {
        let _m = setup();
        let target = format!("{ROOT}/Classes/Service/Baz.php");
        for (after, needle) in [
            ("alias:", "Baz"),
            ("    class:", "Baz"),
            ("arguments:", "Baz"),
        ] {
            let got = definition_at(&yaml_doc(YAML), pos(YAML, after, needle, 1));
            assert_eq!(got.len(), 1, "{after}: {got:?}");
            assert_eq!(got[0].path, target, "{after}");
        }
    }

    #[test]
    fn sv1_unknown_class_and_foreign_files_give_nothing() {
        let _m = setup();
        let y = "services:\n  Vendor\\Other\\Nope:\n    public: true\n";
        assert!(definition_at(&yaml_doc(y), pos(y, "Nope", "Nope", 1)).is_empty());
        let mut d = yaml_doc(YAML);
        d.path = "/p/other/Services.yaml".into();
        assert!(definition_at(&d, pos(YAML, "alias:", "Baz", 1)).is_empty());
        d.path = YAML_PATH.into();
        d.language = "typoscript".into();
        assert!(definition_at(&d, pos(YAML, "alias:", "Baz", 1)).is_empty());
    }

    #[test]
    fn sv1_resource_and_exclude_go_to_their_folders() {
        let _m = setup();
        let got = definition_at(&yaml_doc(YAML), pos(YAML, "resource:", "Classes", 2));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, format!("{ROOT}/Classes"));
        let got = definition_at(&yaml_doc(YAML), pos(YAML, "exclude:", "Model", 1));
        assert_eq!(got[0].path, format!("{ROOT}/Classes/Domain/Model"));
        let y = "services:\n  A\\:\n    resource: '../Nope/*'\n";
        assert!(definition_at(&yaml_doc(y), pos(y, "resource:", "Nope", 1)).is_empty());
    }

    #[test]
    fn sv1_never_panics_on_truncated_yaml() {
        let _m = setup();
        for end in (0..YAML.len()).filter(|i| YAML.is_char_boundary(*i)) {
            let d = yaml_doc(&YAML[..end]);
            for line in 0..14 {
                for character in [0, 3, 12, 40] {
                    let _ = definition_at(&d, Position { line, character });
                }
            }
            let _ = code_actions(&d, Range::default());
        }
    }

    #[test]
    fn sv2_event_listener_moves_to_an_attribute() {
        let _m = setup();
        let sel = pos(YAML, "Vendor\\MyExt\\Listener\\Foo:", "Foo", 1);
        let got = code_actions(&yaml_doc(YAML), Range::new(sel, sel));
        assert_eq!(got.len(), 1, "{got:?}");
        let a = &got[0];
        assert_eq!(a.title, "Move to #[AsEventListener] attribute");
        assert_eq!(a.kind.as_deref(), Some("refactor"));
        assert_eq!(a.edits.len(), 2);
        let (ypath, yedits) = &a.edits[0];
        assert_eq!(ypath, YAML_PATH);
        let yaml_after = apply(YAML, yedits);
        assert!(
            !yaml_after.contains("event.listener") && yaml_after.contains("Alias:"),
            "{yaml_after}"
        );
        let (ppath, pedits) = &a.edits[1];
        assert_eq!(ppath, &format!("{ROOT}/Classes/Listener/Foo.php"));
        let php_after = apply(FOO_PHP, pedits);
        assert!(
            php_after
                .contains("use Foo\\Bar;\nuse TYPO3\\CMS\\Core\\Attribute\\AsEventListener;\n"),
            "{php_after}"
        );
        assert!(
            php_after.contains(
                "/** Docs. */\n#[AsEventListener(identifier: 'my/foo', event: \\Vendor\\MyExt\\Event\\Bar::class)]\nfinal class Foo\n"
            ),
            "{php_after}"
        );
    }

    /// Review of PR l0ng-ai/openidea-plugins#448: a class registered by name only, no resource
    /// glob. After the move, the YAML must still define the service.
    #[test]
    fn sv2_moving_the_only_tag_keeps_the_service_registered() {
        let m = setup();
        let yaml = "services:\n  _defaults:\n    autowire: true\n    autoconfigure: true\n  Vendor\\MyExt\\Listener:\n    tags:\n      - { name: event.listener, identifier: 'e/listener' }\n";
        m.add_file(YAML_PATH, yaml);
        m.add_file(
            &format!("{ROOT}/Classes/Listener.php"),
            "<?php\nnamespace Vendor\\MyExt;\n\nfinal class Listener\n{\n}\n",
        );
        m.bump_project_generation("/p");
        let sel = pos(yaml, "Vendor\\MyExt\\Listener:", "Listener", 1);
        let got = code_actions(&yaml_doc(yaml), Range::new(sel, sel));
        let a = got
            .iter()
            .find(|a| a.title == "Move to #[AsEventListener] attribute")
            .expect("action");
        let after = apply(yaml, &a.edits[0].1);
        assert!(after.ends_with("  Vendor\\MyExt\\Listener: ~\n"), "{after}");
        let ids: Vec<String> = scan_services(&after)
            .entries
            .into_iter()
            .map(|e| e.id)
            .collect();
        assert_eq!(ids, ["Vendor\\MyExt\\Listener"], "the definition stays");
    }

    /// `AsCommand` and `AsController` are not repeatable (`#[\Attribute(\Attribute::TARGET_CLASS)]`
    /// in Symfony 7 and TYPO3 14): a second one makes reflection throw and the container fails.
    #[test]
    fn sv2_a_non_repeatable_attribute_already_on_the_class_is_not_added_again() {
        let m = setup();
        let yaml = "services:\n  _defaults:\n    autoconfigure: true\n  Vendor\\MyExt\\Command\\Run:\n    tags:\n      - { name: console.command, command: 'a:b' }\n";
        m.add_file(YAML_PATH, yaml);
        let sel = pos(yaml, "Command\\Run:", "Run", 1);
        for php in [
            "<?php\nnamespace Vendor\\MyExt\\Command;\n\nuse Symfony\\Component\\Console\\Attribute\\AsCommand;\n\n#[AsCommand(name: 'a:b')]\nfinal class Run\n{\n}\n",
            "<?php\nnamespace Vendor\\MyExt\\Command;\n\n#[\\Symfony\\Component\\Console\\Attribute\\AsCommand('a:b')]\nfinal class Run\n{\n}\n",
        ] {
            m.add_file(&format!("{ROOT}/Classes/Command/Run.php"), php);
            m.bump_project_generation("/p");
            let got = code_actions(&yaml_doc(yaml), Range::new(sel, sel));
            assert!(got.is_empty(), "{got:?}");
        }
        // Without the attribute the move is offered.
        m.add_file(
            &format!("{ROOT}/Classes/Command/Run.php"),
            "<?php\nnamespace Vendor\\MyExt\\Command;\n\nfinal class Run\n{\n}\n",
        );
        m.bump_project_generation("/p");
        assert_eq!(code_actions(&yaml_doc(yaml), Range::new(sel, sel)).len(), 1);
    }

    #[test]
    fn sv2_import_goes_after_the_namespace_when_there_is_no_use() {
        let m = setup();
        let php = "<?php\n\nnamespace Vendor\\MyExt\\Listener;\n\nclass Foo\n{\n}\n";
        m.add_file(&format!("{ROOT}/Classes/Listener/Foo.php"), php);
        let sel = pos(YAML, "Listener\\Foo:", "Foo", 1);
        let got = code_actions(&yaml_doc(YAML), Range::new(sel, sel));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            apply(php, &got[0].edits[1].1),
            "<?php\n\nnamespace Vendor\\MyExt\\Listener;\n\nuse TYPO3\\CMS\\Core\\Attribute\\AsEventListener;\n\n#[AsEventListener(identifier: 'my/foo', event: \\Vendor\\MyExt\\Event\\Bar::class)]\nclass Foo\n{\n}\n"
        );
    }

    #[test]
    fn sv2_not_offered_off_the_entry_for_old_majors_or_without_the_class_file() {
        let m = setup();
        let sel = pos(YAML, "Vendor\\MyExt\\Listener\\Foo:", "Foo", 1);
        let r = Range::new(sel, sel);
        let elsewhere = pos(YAML, "autoconfigure", "autoconfigure", 1);
        assert!(code_actions(&yaml_doc(YAML), Range::new(elsewhere, elsewhere)).is_empty());
        m.add_file(
            &format!("{ROOT}/composer.json"),
            &COMPOSER.replace("^13.4", "^12.4"),
        );
        m.bump_project_generation("/p");
        assert!(
            code_actions(&yaml_doc(YAML), r).is_empty(),
            "12 lacks the attribute"
        );
        m.add_file(&format!("{ROOT}/composer.json"), COMPOSER);
        m.bump_project_generation("/p");
        assert_eq!(code_actions(&yaml_doc(YAML), r).len(), 1);
        let y = YAML.replace("Listener\\Foo:", "Listener\\Missing:");
        let p = pos(&y, "Listener\\Missing:", "Missing", 1);
        assert!(
            code_actions(&yaml_doc(&y), Range::new(p, p)).is_empty(),
            "no PHP file"
        );
    }

    #[test]
    fn fn4_target_setting_replaces_the_default_major() {
        let m = setup();
        assert_eq!(default_major(), 13);
        m.set_setting("target", "\"14\"");
        assert_eq!(default_major(), 14);
        let no_constraint = ExtInfo {
            root: String::new(),
            psr4: Vec::new(),
            majors: Vec::new(),
        };
        assert_eq!(
            (no_constraint.min_major(), no_constraint.max_major()),
            (14, 14)
        );
        let declared = ExtInfo {
            majors: vec![13],
            ..no_constraint
        };
        assert_eq!(declared.max_major(), 13, "a declared constraint wins");
    }

    #[test]
    fn fn4_conformance_can_be_switched_off() {
        let m = setup();
        let text = "<?php\ndeclare(strict_types=1);\n$x = $GLOBALS['TSFE'];\n";
        let doc = php_doc(&format!("{ROOT}/Classes/A.php"), text);
        assert_eq!(diagnostics(&doc).len(), 1);
        m.set_setting("conformance.enabled", "false");
        assert!(diagnostics(&doc).is_empty());
    }

    #[test]
    fn sv2_default_major_is_13_without_a_constraint() {
        let m = setup();
        m.add_file(
            &format!("{ROOT}/composer.json"),
            r#"{"name":"v/my-ext","type":"typo3-cms-extension","autoload":{"psr-4":{"Vendor\\MyExt\\":"Classes/"}},"extra":{"typo3/cms":{"extension-key":"my_ext"}}}"#,
        );
        let sel = pos(YAML, "Listener\\Foo:", "Foo", 1);
        assert_eq!(code_actions(&yaml_doc(YAML), Range::new(sel, sel)).len(), 1);
    }

    fn marker_for(path: &str, text: &str) -> Vec<LineMarker> {
        line_markers(&php_doc(path, text))
    }

    #[test]
    fn sv3_explicit_registration_marks_the_class_line() {
        let _m = setup();
        let got = marker_for(&format!("{ROOT}/Classes/Listener/Foo.php"), FOO_PHP);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].line, 9);
        assert!(
            got[0].tooltip.contains("event.listener"),
            "{}",
            got[0].tooltip
        );
        let t = got[0].target.as_ref().unwrap();
        assert_eq!(t.path, YAML_PATH);
        assert_eq!(t.range.start.line, 6, "points at the service id line");
    }

    #[test]
    fn sv3_autodiscovered_class_is_marked_and_excluded_is_not() {
        let _m = setup();
        let qux = "<?php\nnamespace Vendor\\MyExt\\Service;\nclass Qux {}\n";
        let got = marker_for(&format!("{ROOT}/Classes/Service/Qux.php"), qux);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].line, 2);
        assert!(got[0].tooltip.contains("resource"), "{}", got[0].tooltip);
        let item = "<?php\nnamespace Vendor\\MyExt\\Domain\\Model;\nclass Item {}\n";
        assert!(marker_for(&format!("{ROOT}/Classes/Domain/Model/Item.php"), item).is_empty());
    }

    #[test]
    fn sv3_unregistered_or_non_class_files_have_no_marker() {
        let _m = setup();
        let other = "<?php\nnamespace Vendor\\Other;\nclass Nope {}\n";
        assert!(marker_for("/p/packages/other/Classes/Nope.php", other).is_empty());
        assert!(marker_for(&format!("{ROOT}/ext_localconf.php"), "<?php\n$a = 1;\n").is_empty());
        let mut d = php_doc(&format!("{ROOT}/Classes/Listener/Foo.php"), FOO_PHP);
        d.language = "html".into();
        assert!(line_markers(&d).is_empty());
    }

    #[test]
    fn sv3_scan_is_cached_per_generation() {
        let m = setup();
        let path = format!("{ROOT}/Classes/Listener/Foo.php");
        assert_eq!(marker_for(&path, FOO_PHP).len(), 1);
        m.add_file(YAML_PATH, "services:\n");
        assert_eq!(marker_for(&path, FOO_PHP).len(), 1, "same generation");
        m.bump_project_generation("/p");
        assert!(marker_for(&path, FOO_PHP).is_empty(), "new generation");
    }

    #[test]
    fn cf1_findings_become_warnings_with_the_removed_api_flagged() {
        let _m = setup();
        let text = "<?php\ndeclare(strict_types=1);\n$x = $GLOBALS['TSFE'];\n";
        let got = diagnostics(&php_doc(&format!("{ROOT}/Classes/A.php"), text));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].code.as_deref(), Some("T3-TSFE-GLOBALS"));
        assert_eq!(got[0].severity, Severity::Warning);
        assert!(got[0].deprecated);
        assert_eq!(got[0].range.start.line, 2);
        let got = diagnostics(&php_doc(
            &format!("{ROOT}/Classes/A.php"),
            "<?php\n$a = 1;\n",
        ));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].code.as_deref(), Some("T3-STRICT-TYPES"));
        assert!(!got[0].deprecated);
    }

    #[test]
    fn cf1_strict_types_is_skipped_for_config_files_but_other_checks_stay() {
        let _m = setup();
        for rel in [
            "ext_emconf.php",
            "ext_localconf.php",
            "ext_tables.php",
            "Configuration/TCA/x.php",
            "Configuration/Backend/Routes.php",
        ] {
            let got = diagnostics(&php_doc(&format!("{ROOT}/{rel}"), "<?php\n$a = 1;\n"));
            assert!(got.is_empty(), "{rel}: {got:?}");
        }
        let got = diagnostics(&php_doc(
            &format!("{ROOT}/ext_localconf.php"),
            "<?php\n$x = $GLOBALS['TSFE'];\n",
        ));
        assert_eq!(got.len(), 1, "{got:?}");
    }

    #[test]
    fn cf1_typo3_14_removals_follow_the_target_major() {
        let mock = setup();
        let tca = "<?php\ndeclare(strict_types=1);\n$GLOBALS['TCA']['t']['x'] = [];\n";
        let cases = [
            ("Configuration/TCA/t.php", tca, "T3-TCA-GLOBALS-BASE"),
            (
                "Classes/A.php",
                "<?php\ndeclare(strict_types=1);\n/** @Lazy */\n",
                "T3-EXTBASE-ANNOTATION",
            ),
            (
                "Configuration/Backend/Modules.php",
                "<?php\nreturn ['a' => ['parent' => 'web']];\n",
                "T3-MODULE-PARENT",
            ),
        ];
        for (rel, text, _) in cases {
            let got = diagnostics(&php_doc(&format!("{ROOT}/{rel}"), text));
            assert!(got.is_empty(), "{rel} on the default major: {got:?}");
        }
        mock.add_file(
            &format!("{ROOT}/composer.json"),
            &COMPOSER.replace("^13.4", "^14.0"),
        );
        mock.bump_project_generation("/p");
        for (rel, text, code) in cases {
            let got = diagnostics(&php_doc(&format!("{ROOT}/{rel}"), text));
            assert_eq!(got.len(), 1, "{rel}: {got:?}");
            assert_eq!(got[0].code.as_deref(), Some(code));
            assert!(got[0].deprecated);
        }
        // The old parent names stay as aliases in TYPO3 14: a hint, not a warning.
        let got = diagnostics(&php_doc(&format!("{ROOT}/{}", cases[2].0), cases[2].1));
        assert_eq!(got[0].severity, Severity::Info);
        let got = diagnostics(&php_doc(&format!("{ROOT}/{}", cases[0].0), cases[0].1));
        assert_eq!(got[0].severity, Severity::Warning);
        let ovr = php_doc(&format!("{ROOT}/Configuration/TCA/Overrides/t.php"), tca);
        assert!(diagnostics(&ovr).is_empty());
    }

    #[test]
    fn cf1_module_parent_is_silent_for_an_extension_that_still_supports_13() {
        let mock = setup();
        mock.add_file(
            &format!("{ROOT}/composer.json"),
            &COMPOSER.replace("^13.4", "^13.4 || ^14.3"),
        );
        mock.bump_project_generation("/p");
        let text = "<?php\nreturn ['a' => ['parent' => 'web']];\n";
        let got = diagnostics(&php_doc(
            &format!("{ROOT}/Configuration/Backend/Modules.php"),
            text,
        ));
        assert!(got.is_empty(), "'content' does not exist in 13: {got:?}");
    }

    #[test]
    fn cf1_bundled_libraries_and_test_fixtures_are_not_checked() {
        let _m = setup();
        let lib = "<?php\nnamespace Firebase\\JWT;\n$x = $GLOBALS['TSFE'];\n";
        let rel = "Resources/Private/PHP/php-jwt/src/JWT.php";
        let got = diagnostics(&php_doc(&format!("{ROOT}/{rel}"), lib));
        assert!(got.is_empty(), "{got:?}");
        // Tests describe removed APIs on purpose; only strict_types is still asked for.
        let test = "<?php\n/** Fails when @inject annotation is used. */\n$x = $GLOBALS['TSFE'];\n";
        let got = diagnostics(&php_doc(&format!("{ROOT}/Tests/Unit/ATest.php"), test));
        let codes: Vec<_> = got.iter().filter_map(|d| d.code.as_deref()).collect();
        assert_eq!(codes, vec!["T3-STRICT-TYPES"]);
    }

    #[test]
    fn cf1_only_inside_an_extension_and_only_php() {
        let _m = setup();
        assert!(diagnostics(&php_doc("/p/site/a.php", "<?php\n$a = 1;\n")).is_empty());
        let mut d = php_doc(&format!("{ROOT}/Classes/A.php"), "<?php\n$a = 1;\n");
        d.language = "html".into();
        assert!(diagnostics(&d).is_empty());
    }

    #[test]
    fn cf2_a_missing_emconf_or_documentation_folder_is_never_reported() {
        let _m = setup();
        // The extension has no ext_emconf.php and no Documentation/: nothing says so.
        let got = diagnostics(&php_doc(
            &format!("{ROOT}/Classes/A.php"),
            "<?php\ndeclare(strict_types=1);\nclass A {}\n",
        ));
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn glob_matches_symfony_resource_patterns() {
        assert!(glob_match("/e/Classes/*", "/e/Classes/Foo.php"));
        assert!(!glob_match("/e/Classes/*", "/e/Classes/A/Foo.php"));
        assert!(glob_match(
            "/e/Classes/**/Foo.php",
            "/e/Classes/A/B/Foo.php"
        ));
        assert!(glob_match("/e/Classes/**/Foo.php", "/e/Classes/Foo.php"));
        assert!(glob_match("/e/Classes/{A,B}/*.php", "/e/Classes/B/x.php"));
        assert!(!glob_match("/e/Classes/{A,B}/*.php", "/e/Classes/C/x.php"));
        assert!(glob_match("/e/Cl?sses", "/e/Classes"));
    }

    /// Feeds the PHP, composer and Services.yaml files below `dir` to the mock host.
    fn feed(mock: &MockHost, dir: &std::path::Path, files: &mut Vec<String>) {
        let Ok(rd) = std::fs::read_dir(dir) else {
            return;
        };
        for e in rd.flatten() {
            let p = e.path();
            let name = e.file_name().to_string_lossy().to_string();
            if p.is_dir() {
                if !matches!(name.as_str(), ".git" | "node_modules" | "vendor" | ".kiro") {
                    feed(mock, &p, files);
                }
            } else if (name.ends_with(".php") || name == "composer.json" || name == "Services.yaml")
                && let Ok(t) = std::fs::read_to_string(&p)
            {
                let path = p.to_string_lossy().to_string();
                mock.add_file(&path, &t);
                files.push(path);
            }
        }
    }

    /// Prints counts and timings only, never file content.
    fn real_tree(root: &str) {
        use std::collections::BTreeMap;
        use std::time::Instant;
        use t3idea_project::attributes::conversions;
        let mock = MockHost::install();
        mock.set_project_root(Some(root));
        let mut files = Vec::new();
        feed(&mock, std::path::Path::new(root), &mut files);
        let project = host::project_of(&format!("{root}/x")).expect("project");
        let exts = cached_extensions(&project).unwrap();
        let yamls: Vec<&String> = files
            .iter()
            .filter(|f| f.ends_with("/Configuration/Services.yaml"))
            .collect();
        let t0 = Instant::now();
        let (mut items, mut resolved, mut offered, mut convertible) = (0, 0, 0, 0);
        for path in &yamls {
            let text = project.read_file(path).unwrap();
            let doc = yaml_doc_at(path, &text);
            let scan = scan_services(&text);
            convertible += conversions(&scan).len();
            for item in &scan.items {
                items += 1;
                let at = text::position(&text, item.range.start);
                if !definition_at(&doc, at).is_empty() {
                    resolved += 1;
                }
            }
            for e in &scan.entries {
                let p = text::position(&text, e.id_range.start);
                offered += code_actions(&doc, Range::new(p, p)).len();
            }
        }
        let t_yaml = t0.elapsed();
        let t1 = Instant::now();
        let mut by_code: BTreeMap<String, usize> = BTreeMap::new();
        let (mut php_files, mut slowest) = (0, std::time::Duration::ZERO);
        for f in files.iter().filter(|f| f.ends_with(".php")) {
            if !exts
                .keys()
                .iter()
                .any(|k| f.starts_with(&format!("{}/", exts.root_of(k).unwrap())))
            {
                continue;
            }
            php_files += 1;
            let text = project.read_file(f).unwrap();
            let t = Instant::now();
            for d in diagnostics(&php_doc(f, &text)) {
                *by_code.entry(d.code.unwrap_or_default()).or_default() += 1;
            }
            slowest = slowest.max(t.elapsed());
        }
        let t_php = t1.elapsed();
        println!(
            "extensions: {}; Services.yaml: {}; items: {items}, definitions resolved: {resolved}",
            exts.keys().len(),
            yamls.len()
        );
        println!(
            "SV-2: {convertible} conversions in YAML, {offered} actions offered; yaml pass {t_yaml:?}"
        );
        println!(
            "CF: {php_files} PHP files in extensions, findings by code {by_code:?}; php pass {t_php:?}, slowest file {slowest:?}"
        );
    }

    fn yaml_doc_at(path: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: "yaml".into(),
            version: 1,
            text: text.into(),
        }
    }

    #[test]
    #[ignore]
    fn real_tree_smoke() {
        let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
            eprintln!("T3_PROJECT_ROOT unset: skipped");
            return;
        };
        real_tree(&root);
    }
}
