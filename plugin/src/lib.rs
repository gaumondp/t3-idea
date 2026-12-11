//! T3-Idea: TYPO3 support for OpenIDEA. Logic lives in the `t3idea-*` crates;
//! this crate maps it onto the OpenIDEA plugin API.

mod debug;
mod ext;
mod fluid;
mod fluid_tokens;
mod fluid_vh;
mod index;
mod labels;
mod navigation;
mod republish;
mod services;
mod settings;
mod site_settings;
mod tca;
mod ts;
mod ts_extra;
mod ts_nav;
mod ts_ref;
mod warm;

use openidea_plugin::diagnostics::{DiagnosticsProvider, Document};
use openidea_plugin::hover::{Hover, HoverProvider};
use openidea_plugin::language_features::{DocumentLink, FormatOptions, LanguageFeatures};
use openidea_plugin::providers::{CodeAction, CompletionItem, LineMarker, Providers};
use openidea_plugin::semantic_tokens::{SemanticToken, SemanticTokens};
use openidea_plugin::syntax::{Fold, Symbol, SyntaxProvider, Token};
use openidea_plugin::{
    Context, Diagnostic, Error, Event, Invocation, Location, Plugin, Position, Range, TextEdit,
    register_plugin,
};

/// The plugin instance. Its indexes live in `index` (per thread, rebuilt by `warm`).
#[derive(Default)]
pub struct T3Idea;

impl Plugin for T3Idea {
    /// A new instance: problems an earlier one published may be outdated, so they are cleared
    /// (see `republish`).
    fn activate(&mut self, ctx: &Context) -> Result<(), Error> {
        debug::remember(ctx);
        republish::clear_all();
        Ok(())
    }

    fn run_command(
        &mut self,
        id: &str,
        _ctx: &Invocation,
        _arg: Option<&str>,
    ) -> Result<Option<String>, Error> {
        match id {
            "debug-report" => debug::run_report(),
            _ => Err(Error::NotFound(format!("command {id}"))),
        }
    }

    /// Indexes the projects the events concern, in the background (see `warm`).
    fn handle_events(&mut self, events: &[Event], _ctx: &Invocation) {
        let opened: Vec<&str> = events
            .iter()
            .filter_map(|e| match e {
                Event::FileOpened(path) => Some(path.as_str()),
                _ => None,
            })
            .collect();
        let mut built = false;
        for root in warm::projects_of(events) {
            if let Some(project) = openidea_plugin::host::project_of(&root) {
                match warm::warm(&project) {
                    warm::Warmed::Indexed { built: b } => {
                        // Files opened meanwhile had their problems asked while we indexed.
                        if b {
                            let prefix = format!("{}/", root.trim_end_matches('/'));
                            for path in opened.iter().filter(|p| p.starts_with(&prefix)) {
                                republish::note_opened(path);
                            }
                        }
                        built |= b;
                        republish::after_index(&project, all_diagnostics);
                    }
                    warm::Warmed::NotTypo3 => republish::forget(&project),
                    warm::Warmed::Cancelled => {}
                }
            }
        }
        if built {
            index::indexing_ended();
        }
    }
}

impl SyntaxProvider for T3Idea {
    fn highlights(&mut self, language: &str, text: &str) -> Vec<Token> {
        index::editor("highlights", || {
            let tokens = ts::highlights(language, text);
            debug::check_highlights(language, text, tokens.len());
            tokens
        })
    }

    fn outline(&mut self, language: &str, text: &str) -> Vec<Symbol> {
        index::editor("outline", || ts::outline(language, text))
    }

    fn folding(&mut self, language: &str, text: &str) -> Vec<Fold> {
        index::editor("folding", || ts::folding(language, text))
    }
}

impl DiagnosticsProvider for T3Idea {
    fn diagnostics(&mut self, doc: &Document) -> Vec<Diagnostic> {
        index::editor(&format!("diagnostics {}", doc.path), || {
            let (out, missed) = index::missed(|| all_diagnostics(doc));
            republish::after_answer(doc, missed);
            out
        })
    }
}

/// Every problem of `doc` from every module.
fn all_diagnostics(doc: &Document) -> Vec<Diagnostic> {
    let mut out = match doc.language.as_str() {
        "typoscript" | "tsconfig" => ts::diagnostics(&doc.language, &doc.text),
        _ => Vec::new(),
    };
    out.extend(labels::diagnostics(doc));
    out.extend(fluid::diagnostics(doc));
    out.extend(fluid_vh::diagnostics(doc));
    out.extend(tca::diagnostics(doc));
    out.extend(services::diagnostics(doc));
    out.extend(navigation::diagnostics(doc));
    out
}

impl LanguageFeatures for T3Idea {
    fn document_links(&mut self, doc: &Document) -> Vec<DocumentLink> {
        index::editor("document_links", || ext::links_for(doc))
    }

    fn format(
        &mut self,
        doc: &Document,
        range: Option<Range>,
        options: FormatOptions,
    ) -> Result<Vec<TextEdit>, Error> {
        index::editor("format", || ts_extra::format(doc, range, options))
    }
}

impl Providers for T3Idea {
    fn definition(&mut self, doc: &Document, at: Position) -> Vec<Location> {
        index::editor("definition", || {
            let mut out = labels::definition_at(doc, at);
            if is_typoscript(&doc.language) {
                out.extend(ts_nav::definition_at(doc, at));
            }
            out.extend(fluid::definition_at(doc, at));
            out.extend(tca::definition_at(doc, at));
            out.extend(services::definition_at(doc, at));
            out.extend(navigation::definition_at(doc, at));
            out.extend(ext::definition_at(doc, at));
            out.dedup();
            out
        })
    }

    fn completion(
        &mut self,
        doc: &Document,
        at: Position,
        trigger: Option<&str>,
    ) -> Vec<CompletionItem> {
        index::editor(&format!("completion {}", doc.path), || {
            if is_typoscript(&doc.language) {
                let mut out = ts_nav::completion(doc, at, trigger);
                out.extend(labels::completion(doc, at));
                out
            } else {
                let mut out = labels::completion(doc, at);
                out.extend(fluid::completion(doc, at, trigger));
                out.extend(fluid_vh::completion(doc, at));
                out.extend(tca::completion(doc, at, trigger));
                out.extend(navigation::completion(doc, at, trigger));
                out
            }
        })
    }

    fn code_actions(&mut self, doc: &Document, selection: Range) -> Vec<CodeAction> {
        index::editor("code_actions", || {
            let mut out: Vec<CodeAction> = labels::diagnostics(doc)
                .into_iter()
                .filter(|d| {
                    d.code.as_deref() == Some("T3-LBL-MISSING-KEY")
                        && intersects(&d.range, &selection)
                })
                .filter_map(|d| labels::quick_fix_create_label(doc, d.range))
                .collect();
            out.extend(fluid_tokens::code_actions(doc, selection));
            out.extend(services::code_actions(doc, selection));
            out.extend(ts_extra::code_actions(doc, selection));
            out
        })
    }

    fn line_markers(&mut self, doc: &Document) -> Vec<LineMarker> {
        index::editor(&format!("line_markers {}", doc.path), || {
            let mut out = services::line_markers(doc);
            out.extend(navigation::line_markers(doc));
            out
        })
    }
}

fn is_typoscript(language: &str) -> bool {
    matches!(language, "typoscript" | "tsconfig")
}

fn intersects(a: &Range, b: &Range) -> bool {
    (a.start.line, a.start.character) <= (b.end.line, b.end.character)
        && (b.start.line, b.start.character) <= (a.end.line, a.end.character)
}

impl HoverProvider for T3Idea {
    fn hover(&mut self, doc: &Document, at: Position) -> Option<Hover> {
        index::editor("hover", || {
            labels::hover(doc, at)
                .or_else(|| fluid_vh::hover(doc, at))
                .or_else(|| ts_extra::hover(doc, at))
        })
    }
}

impl SemanticTokens for T3Idea {
    fn semantic_tokens(&mut self, doc: &Document) -> Vec<SemanticToken> {
        index::editor("semantic_tokens", || fluid_tokens::semantic_tokens(doc))
    }
}

register_plugin!(
    T3Idea,
    syntax,
    diagnostics,
    language_features,
    providers,
    semantic_tokens,
    hover
);

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::text;

    #[test]
    fn dbg4_highlights_note_an_unknown_language_but_not_a_good_answer() {
        let mock = MockHost::install();
        mock.set_setting("debug.enabled", "true");
        assert!(!T3Idea.highlights("typoscript", "page = PAGE").is_empty());
        assert!(!mock.output().contains_key("T3-Idea"));
        T3Idea.highlights("html", "<p>");
        let o = mock.output().get("T3-Idea").cloned().unwrap_or_default();
        assert!(o.contains("highlights: unknown language html"), "{o}");
    }

    #[test]
    fn dbg7_the_debug_report_is_a_command_and_activation_feeds_it() {
        let mock = MockHost::install();
        let mut plugin = T3Idea;
        plugin
            .activate(&Context {
                plugin_id: "t3idea.t3-idea".into(),
                plugin_version: "7.7.7".into(),
                api_version: "1.19".into(),
                capabilities: vec!["clipboard".into()],
            })
            .unwrap();
        assert_eq!(
            plugin
                .run_command("debug-report", &mock.invocation(), None)
                .unwrap(),
            None
        );
        assert!(mock.clipboard().unwrap().contains("plugin: 7.7.7"));
        assert!(matches!(
            plugin.run_command("nope", &mock.invocation(), None),
            Err(Error::NotFound(_))
        ));
    }

    #[test]
    fn typoscript_problems_reach_the_host_while_typing() {
        let mock = MockHost::install();
        mock.open_editor("/project/a.typoscript", "typoscript", "lib.a {\n", &[]);
        mock.refresh_diagnostics(&mut T3Idea);
        let got = &mock.provider_diagnostics()["/project/a.typoscript"];
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].code.as_deref(), Some("TS001"));
    }

    #[test]
    fn ext_references_are_links_in_any_language() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file(
            "/p/packages/e/composer.json",
            r#"{"name":"v/e","type":"typo3-cms-extension","extra":{"typo3/cms":{"extension-key":"e"}}}"#,
        );
        let doc = Document {
            path: "/p/a.html".into(),
            language: "html".into(),
            version: 1,
            text: "src=\"EXT:e/x.png\"".into(),
        };
        assert!(
            T3Idea.document_links(&doc).is_empty(),
            "an editor call never builds the index itself"
        );
        warm_on_open(&mock, &doc.path);
        let links = T3Idea.document_links(&doc);
        assert_eq!(links.len(), 1);
        assert_eq!(links[0].target, "/p/packages/e/x.png");
    }

    /// Delivers the `file-opened` event the host sends, which indexes the project.
    fn warm_on_open(mock: &MockHost, path: &str) {
        T3Idea.handle_events(&[Event::FileOpened(path.into())], &mock.invocation());
    }

    #[test]
    fn hover_reaches_labels_and_viewhelper_arguments() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file(
            "/p/packages/e/composer.json",
            r#"{"name":"v/e","type":"typo3-cms-extension","extra":{"typo3/cms":{"extension-key":"e"}}}"#,
        );
        mock.add_file(
            "/p/packages/e/Resources/Private/Language/locallang.xlf",
            "<xliff><file source-language=\"en\"><body><trans-unit id=\"k\"><source>Text</source></trans-unit></body></file></xliff>",
        );
        let doc = Document {
            path: "/p/packages/e/Resources/Private/Templates/A.html".into(),
            language: "html".into(),
            version: 1,
            text: "<f:for each=\"{a}\" as=\"i\"><f:translate key=\"k\"/></f:for>".into(),
        };
        let at = |n: &str, d: usize| text::position(&doc.text, doc.text.find(n).unwrap() + d);
        warm_on_open(&mock, &doc.path);
        let h = T3Idea.hover(&doc, at("each", 1)).expect("argument hover");
        assert!(h.markdown.contains("| each | array | yes |"));
        let h = T3Idea.hover(&doc, at("\"k\"", 1)).expect("label hover");
        assert!(h.markdown.contains("| default | Text |"));
    }

    #[test]
    fn fn6_a_php_file_gets_conformance_warnings_once_the_project_is_indexed() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file(
            "/p/packages/e/composer.json",
            r#"{"name":"v/e","type":"typo3-cms-extension","require":{"typo3/cms-core":"^14.3"},"extra":{"typo3/cms":{"extension-key":"e"}}}"#,
        );
        let path = "/p/packages/e/Classes/A.php";
        let php =
            "<?php\nnamespace V\\E;\nfinal class A { function f() { return $GLOBALS['TSFE']; } }\n";
        mock.add_file(path, php);
        mock.open_editor(path, "php", php, &[]);
        mock.refresh_diagnostics(&mut T3Idea);
        let before = mock
            .provider_diagnostics()
            .get(path)
            .cloned()
            .unwrap_or_default();
        assert!(
            before.is_empty(),
            "no index yet: nothing, and no build: {before:?}"
        );
        warm_on_open(&mock, path);
        mock.refresh_diagnostics(&mut T3Idea);
        let codes: Vec<_> = mock.provider_diagnostics()[path]
            .iter()
            .filter_map(|d| d.code.clone())
            .collect();
        assert!(codes.iter().any(|c| c == "T3-TSFE-GLOBALS"), "{codes:?}");
        assert!(codes.iter().any(|c| c == "T3-STRICT-TYPES"), "{codes:?}");
    }

    /// A TYPO3 14 extension with one PHP class that uses `$GLOBALS['TSFE']`, open in the editor.
    fn tsfe_class(mock: &MockHost) -> &'static str {
        mock.set_project_root(Some("/p"));
        mock.add_file(
            "/p/packages/e/composer.json",
            r#"{"name":"v/e","type":"typo3-cms-extension","require":{"typo3/cms-core":"^14.3"},"extra":{"typo3/cms":{"extension-key":"e"}}}"#,
        );
        let path = "/p/packages/e/Classes/A.php";
        let php = "<?php\ndeclare(strict_types=1);\nfunction f() { return $GLOBALS['TSFE']; }\n";
        mock.add_file(path, php);
        mock.open_editor(path, "php", php, &[]);
        path
    }

    fn codes(d: Option<&Vec<Diagnostic>>) -> Vec<String> {
        d.into_iter()
            .flatten()
            .filter_map(|d| d.code.clone())
            .collect()
    }

    #[test]
    fn a_file_answered_before_the_index_gets_its_problems_once_it_is_built() {
        let mock = MockHost::install();
        let path = tsfe_class(&mock);
        // The host asks once, right after opening, and then only after an edit.
        mock.refresh_diagnostics(&mut T3Idea);
        assert!(codes(mock.provider_diagnostics().get(path)).is_empty());
        warm_on_open(&mock, path);
        assert_eq!(
            codes(mock.diagnostics().get(path)),
            ["T3-TSFE-GLOBALS"],
            "published after indexing, without waiting for an edit"
        );
        // The next timely provider answer takes over: the published copy is cleared.
        later();
        mock.refresh_diagnostics(&mut T3Idea);
        assert_eq!(
            codes(mock.provider_diagnostics().get(path)),
            ["T3-TSFE-GLOBALS"]
        );
        assert!(codes(mock.diagnostics().get(path)).is_empty());
    }

    /// Waits past the host's 50 ms editor deadline, so the next provider call is not one that
    /// was queued behind the indexing.
    fn later() {
        std::thread::sleep(std::time::Duration::from_millis(
            index::QUEUED_MS as u64 + 10,
        ));
    }

    #[test]
    fn a_file_opened_while_indexing_gets_its_problems_even_if_its_answer_was_queued() {
        let mock = MockHost::install();
        let path = tsfe_class(&mock);
        // The open event starts the indexing; the host's request waits behind it.
        warm_on_open(&mock, path);
        assert_eq!(
            codes(mock.diagnostics().get(path)),
            ["T3-TSFE-GLOBALS"],
            "the opened file is published right after the indexing"
        );
        // The queued answer runs just after; the host already dropped it, so it must not
        // clear the published copy.
        mock.refresh_diagnostics(&mut T3Idea);
        assert_eq!(codes(mock.diagnostics().get(path)), ["T3-TSFE-GLOBALS"]);
        later();
        mock.refresh_diagnostics(&mut T3Idea);
        assert!(
            codes(mock.diagnostics().get(path)).is_empty(),
            "a timely answer takes over"
        );
    }

    #[test]
    fn a_new_instance_clears_what_an_earlier_one_published() {
        let mock = MockHost::install();
        let path = tsfe_class(&mock);
        mock.refresh_diagnostics(&mut T3Idea);
        warm_on_open(&mock, path);
        assert!(!codes(mock.diagnostics().get(path)).is_empty());
        // An idle reclaim drops the instance; the published problems stay in the host.
        T3Idea
            .activate(&mock.context("t3idea.t3-idea"))
            .expect("activate");
        assert!(codes(mock.diagnostics().get(path)).is_empty());
    }

    #[test]
    fn other_languages_are_left_alone() {
        let mock = MockHost::install();
        mock.open_editor("/project/a.txt", "text", "lib.a {\n", &[]);
        mock.refresh_diagnostics(&mut T3Idea);
        assert!(
            mock.provider_diagnostics()
                .get("/project/a.txt")
                .is_none_or(|d| d.is_empty())
        );
    }
}

#[cfg(test)]
mod data_files {
    use std::collections::HashSet;

    fn check(name: &str, json: &str) {
        let v: serde_json::Value =
            serde_json::from_str(json).unwrap_or_else(|e| panic!("{name}: {e}"));
        let mut prefixes = HashSet::new();
        for (title, entry) in v
            .as_object()
            .unwrap_or_else(|| panic!("{name}: not an object"))
        {
            let list = |key: &str| match &entry[key] {
                serde_json::Value::String(s) => vec![s.clone()],
                serde_json::Value::Array(a) => a
                    .iter()
                    .filter_map(|x| x.as_str().map(String::from))
                    .collect(),
                _ => Vec::new(),
            };
            assert!(!list("body").is_empty(), "{name}: {title} has no body");
            let own = list("prefix");
            assert!(!own.is_empty(), "{name}: {title} has no prefix");
            for p in own {
                assert!(prefixes.insert(p.clone()), "{name}: duplicate prefix {p}");
            }
        }
    }

    #[test]
    fn snippet_files_are_valid_and_prefixes_unique() {
        check("typoscript", include_str!("../snippets/typoscript.json"));
        check("tsconfig", include_str!("../snippets/tsconfig.json"));
    }
}

#[cfg(test)]
mod manifest_files {
    #[test]
    fn ts1_legacy_txt_names_are_claimed_and_settings_are_declared() {
        let lang = include_str!("../languages/typoscript.toml");
        assert!(lang.contains(r#"filenames = ["setup.txt", "constants.txt"]"#));
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../settings/schema.json")).unwrap();
        for key in [
            "target",
            "fluidNamespaces",
            "labelCalls",
            "conformance.enabled",
        ] {
            assert!(
                schema["properties"][key]["default"] != serde_json::Value::Null,
                "{key}"
            );
        }
        assert!(include_str!("../plugin.toml").contains("schema = \"settings/schema.json\""));
    }

    #[test]
    fn dbg8_the_debug_mode_is_declared_and_documented() {
        let manifest = include_str!("../plugin.toml");
        assert!(manifest.contains("id = \"debug-report\""));
        assert!(manifest.contains("title = \"T3-Idea: Copy Debug Report\""));
        assert!(manifest.contains("optional = [\"clipboard\"]"));
        assert!(
            manifest.contains("\"clipboard\" = "),
            "an optional capability has its reason"
        );
        assert!(manifest.contains("version = \"0.1.3\""));
        assert!(manifest.contains("0.1.2: debug mode"));
        assert!(manifest.contains("change-notes = \"0.1.3: "));
        let schema: serde_json::Value =
            serde_json::from_str(include_str!("../settings/schema.json")).unwrap();
        assert_eq!(schema["properties"]["debug.enabled"]["default"], false);
        assert_eq!(
            include_str!("../Cargo.toml")
                .lines()
                .find(|l| l.starts_with("version"))
                .unwrap(),
            "version = \"0.1.3\""
        );
        let readme = include_str!("../../README.md");
        assert!(readme.contains("## Debug mode"));
        assert!(readme.contains("Copy Debug Report"));
        assert!(readme.contains("Output: T3-Idea"));
        assert!(readme.contains("debug.enabled") || readme.contains("Debug mode"));
        assert!(readme.contains("| `clipboard` |"));
        assert!(!readme.contains("asks for two low-risk capabilities"));
        assert!(readme.contains(crate::debug::ISSUES_URL));
    }

    #[test]
    fn the_package_carries_its_licence_and_no_email_address() {
        let manifest = include_str!("../plugin.toml");
        assert!(manifest.contains("license = \"Apache-2.0\""));
        // `openidea-plugin pack` bundles a LICENSE only from the plugin folder.
        assert!(include_str!("../LICENSE").contains("Apache License"));
        assert_eq!(include_str!("../LICENSE"), include_str!("../../LICENSE"));
        let authors = manifest
            .lines()
            .find(|l| l.starts_with("authors"))
            .expect("authors");
        assert!(!authors.contains('@'), "no email is published: {authors}");
    }

    #[test]
    fn a_marketplace_search_for_typo3_finds_the_plugin() {
        let manifest = include_str!("../plugin.toml");
        let field = |key: &str| {
            manifest
                .lines()
                .find(|l| l.starts_with(&format!("{key} =")))
                .unwrap_or_default()
                .to_string()
        };
        assert!(
            field("description")
                .contains("A TYPO3-centric plugin for TypoScript, Fluid, XLIFF and TCA."),
            "the README slogan opens the description"
        );
        assert!(field("name").contains("T3"));
        assert!(field("categories").contains("frameworks"));
        let readme = include_str!("../../README.md");
        assert!(
            readme.contains("**A TYPO3-centric plugin for TypoScript, Fluid, XLIFF and TCA.**")
        );
    }

    #[test]
    fn the_icon_fits_the_manifest_rules() {
        assert!(include_str!("../plugin.toml").contains("icon = \"icon.svg\""));
        let svg = include_str!("../icon.svg");
        assert!(svg.len() <= 16 * 1024, "at most 16 KiB");
        for banned in ["<script", "foreignObject", "href=", "<image"] {
            assert!(!svg.contains(banned), "the host refuses {banned}");
        }
        assert!(svg.contains("#FF8700"), "TYPO3 orange");
    }
}

#[cfg(test)]
mod templates {
    const PHP: [(&str, &str); 5] = [
        (
            "EventListener",
            include_str!("../templates/EventListener.php"),
        ),
        (
            "ConsoleCommand",
            include_str!("../templates/ConsoleCommand.php"),
        ),
        ("Middleware", include_str!("../templates/Middleware.php")),
        (
            "ActionController",
            include_str!("../templates/ActionController.php"),
        ),
        ("ViewHelper", include_str!("../templates/ViewHelper.php")),
    ];

    #[test]
    fn gn1_php_templates_are_strict_namespaced_and_documented() {
        for (name, text) in PHP {
            assert!(
                text.starts_with("<?php\n\ndeclare(strict_types=1);\n"),
                "{name}: strict_types"
            );
            assert!(
                text.contains("namespace $PACKAGE$;"),
                "{name}: namespace placeholder"
            );
            assert!(text.contains("class $NAME$"), "{name}: class placeholder");
            assert!(text.contains("$END$"), "{name}: caret placeholder");
            assert!(text.contains("/**"), "{name}: doc comments");
        }
    }

    #[test]
    fn gn2_templates_use_attributes_of_the_supported_typo3_versions() {
        let find = |n: &str| {
            PHP.iter()
                .find(|(x, _)| *x == n)
                .map(|(_, t)| *t)
                .unwrap_or_default()
        };
        assert!(find("EventListener").contains("#[AsEventListener("));
        assert!(find("ConsoleCommand").contains("#[AsCommand("));
        assert!(!find("EventListener").contains("ObjectManager"));
    }
}
