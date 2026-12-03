//! TS-4 formatting, TS-12 include quick fix, TS-10 hover for TypoScript and TSconfig.
//!
//! Hover reuses the cached `ts_nav` index through `ts_nav::definition_at`; it never rebuilds
//! the index per call. `document_symbols` comes from the syntax provider, not from here.

// Not called yet: the coordinator wires `format`, `code_actions` and `hover` into the traits.

use openidea_plugin::host;
use openidea_plugin::hover::Hover;
use openidea_plugin::language_features::{Document, FormatOptions};
use openidea_plugin::providers::CodeAction;
use openidea_plugin::{Error, Position, Range, TextEdit, text};
use t3idea_typoscript as ts;

use crate::ext::cached_extensions;
use crate::ts_nav;

/// Most places a path hover lists.
const MAX_PLACES: usize = 5;
/// Longest value shown in a hover, in characters.
const MAX_VALUE: usize = 80;

fn is_typoscript(doc: &Document) -> bool {
    matches!(doc.language.as_str(), "typoscript" | "tsconfig")
}

/// TS-4: indentation edits for the whole document (2 spaces per nesting level).
/// `range` and `options` are ignored.
// shortcut: whole document only, tab size fixed at 2; honour the range when partial formatting is asked for.
pub fn format(
    doc: &Document,
    _range: Option<Range>,
    _options: FormatOptions,
) -> Result<Vec<TextEdit>, Error> {
    if !is_typoscript(doc) {
        return Ok(Vec::new());
    }
    Ok(ts::format_edits(&doc.text)
        .into_iter()
        .map(|e| TextEdit {
            range: Range {
                start: text::position(&doc.text, e.range.start),
                end: text::position(&doc.text, e.range.end),
            },
            text: e.new_text,
        })
        .collect())
}

/// TS-12: "Replace with @import" for each convertible `<INCLUDE_TYPOSCRIPT: ...>` line touched
/// by `selection`. Lines with `condition=` get nothing.
pub fn code_actions(doc: &Document, selection: Range) -> Vec<CodeAction> {
    if !is_typoscript(doc) {
        return Vec::new();
    }
    let mut out = Vec::new();
    let mut start = 0;
    for (n, line) in doc.text.split('\n').enumerate() {
        let n = n as u32;
        let first = start + (line.len() - line.trim_start().len());
        start += line.len() + 1;
        let body = line.trim();
        if n < selection.start.line
            || n > selection.end.line
            || !body.starts_with("<INCLUDE_TYPOSCRIPT:")
        {
            continue;
        }
        let Ok(import) = ts::convert_include(body) else {
            continue;
        };
        let range = Range {
            start: text::position(&doc.text, first),
            end: text::position(&doc.text, first + body.len()),
        };
        out.push(CodeAction {
            title: "Replace with @import".into(),
            kind: Some("quickfix".into()),
            preferred: true,
            edits: vec![(
                doc.path.clone(),
                vec![TextEdit {
                    range,
                    text: import,
                }],
            )],
            data: None,
        });
    }
    out
}

fn operator(op: ts::Operator) -> &'static str {
    match op {
        ts::Operator::Assign => "=",
        ts::Operator::MultiLine => "(",
        ts::Operator::Copy => "<",
        ts::Operator::Reference => "=<",
        ts::Operator::Unset => ">",
        ts::Operator::Modify => ":=",
    }
}

/// One-line inline-code form of a value, shortened.
fn short(value: &str) -> String {
    let one: String = value.trim().lines().next().unwrap_or("").replace('`', "'");
    if one.chars().count() > MAX_VALUE {
        format!("{}…", one.chars().take(MAX_VALUE).collect::<String>())
    } else {
        one
    }
}

/// `file` (line) and, when the entry can be read back, `operator value`.
fn place(loc: &openidea_plugin::Location, kind: ts::SourceKind, path: &str) -> String {
    let at = format!("`{}:{}`", loc.path, loc.range.start.line + 1);
    let entry = host::project_of(&loc.path)
        .and_then(|p| p.read_file(&loc.path).ok())
        .and_then(|src| {
            ts::entries(&src, kind).into_iter().find(|e| {
                e.path == path && text::position(&src, e.path_range.start) == loc.range.start
            })
        });
    match entry {
        Some(e) if e.operator == ts::Operator::Unset => format!("- `>` {at}"),
        Some(e) => format!("- `{} {}` {at}", operator(e.operator), short(&e.value)),
        None => format!("- {at}"),
    }
}

/// TS-10: Markdown hover for a `{$constant}`, a path segment or an `EXT:` reference.
pub fn hover(doc: &Document, at: Position) -> Option<Hover> {
    if !is_typoscript(doc) {
        return None;
    }
    let offset = text::offset(&doc.text, at)?;
    let kind = ts_nav::kind_of(&doc.path);
    let kind = if doc.language == "tsconfig" {
        ts::SourceKind::TsConfig
    } else {
        kind
    };
    let span = |r: &std::ops::Range<usize>| Range {
        start: text::position(&doc.text, r.start),
        end: text::position(&doc.text, r.end),
    };
    match ts::at_offset(&doc.text, offset, kind)? {
        ts::Target::Constant { name, range } => {
            let places = ts_nav::definition_at(doc, at);
            let mut md = format!("**Constant** `{name}`");
            if places.is_empty() {
                md.push_str("\n\nNot defined in the project.");
            }
            for loc in places.iter().take(MAX_PLACES) {
                md.push('\n');
                md.push_str(&place(loc, ts::SourceKind::Constants, &name));
            }
            Some(Hover::new(md).range(span(&range)))
        }
        ts::Target::Path { segment, path } => {
            let places = ts_nav::definition_at(doc, at);
            let mut md = format!("`{path}`");
            if places.len() > MAX_PLACES {
                md.push_str(&format!(" ({} places, first {MAX_PLACES})", places.len()));
            }
            for loc in places.iter().take(MAX_PLACES) {
                md.push('\n');
                md.push_str(&place(loc, kind, &path));
            }
            if let Some(text) = ts_nav::describe_path(doc, &path) {
                md.push_str(&format!("\n\nReference: {text}"));
            }
            Some(Hover::new(md).range(span(&segment)))
        }
        ts::Target::ExtPath { text: word, range } => {
            let project = host::project_of(&doc.path)?;
            let resolved = cached_extensions(&project).ok()?.resolve(&word)?;
            Some(Hover::new(format!("`{resolved}`")).range(span(&range)))
        }
        ts::Target::ImportTarget { .. } => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    fn doc(path: &str, language: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: language.into(),
            version: 1,
            text: text.into(),
        }
    }

    fn pos(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    fn apply(text: &str, edits: &[TextEdit]) -> String {
        let mut sorted: Vec<_> = edits.iter().collect();
        sorted.sort_by_key(|e| std::cmp::Reverse((e.range.start.line, e.range.start.character)));
        let mut out = text.to_string();
        for e in sorted {
            let a = text::offset(&out, e.range.start).unwrap();
            let b = text::offset(&out, e.range.end).unwrap();
            out.replace_range(a..b, &e.text);
        }
        out
    }

    const OPTS: FormatOptions = FormatOptions {
        tab_size: 4,
        insert_spaces: false,
    };

    #[test]
    fn ts4_format_indents_two_spaces_per_level() {
        let d = doc(
            "/p/a.typoscript",
            "typoscript",
            "a {\nb = 1\n    c {\nd = 2\n}\n}\n",
        );
        let edits = format(&d, None, OPTS).unwrap();
        assert_eq!(
            apply(&d.text, &edits),
            "a {\n  b = 1\n  c {\n    d = 2\n  }\n}\n"
        );
    }

    #[test]
    fn ts4_formatted_text_and_other_languages_give_no_edits() {
        let ok = doc("/p/a.typoscript", "typoscript", "a {\n  b = 1\n}\n");
        assert!(format(&ok, None, OPTS).unwrap().is_empty());
        let other = doc("/p/a.txt", "text", "a {\nb = 1\n}\n");
        assert!(format(&other, None, OPTS).unwrap().is_empty());
    }

    #[test]
    fn ts4_edit_columns_are_utf16() {
        let d = doc("/p/a.typoscript", "typoscript", "a {\n  é = 😀\n}\n");
        assert!(format(&d, None, OPTS).unwrap().is_empty());
        let d = doc("/p/a.typoscript", "typoscript", "a {\n    é = 😀\n}\n");
        let edits = format(&d, None, OPTS).unwrap();
        assert_eq!(edits.len(), 1);
        assert_eq!(edits[0].range.start, pos(1, 0));
        assert_eq!(edits[0].range.end, pos(1, 4));
    }

    const INC: &str = "a = 1\n  <INCLUDE_TYPOSCRIPT: source=\"FILE:EXT:x/y.typoscript\">\n";

    #[test]
    fn ts12_include_line_offers_replace_with_import() {
        let d = doc("/p/a.typoscript", "typoscript", INC);
        let got = code_actions(&d, Range::new(pos(1, 5), pos(1, 5)));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].title, "Replace with @import");
        assert_eq!(got[0].kind.as_deref(), Some("quickfix"));
        let (path, edits) = &got[0].edits[0];
        assert_eq!(path, "/p/a.typoscript");
        assert_eq!(apply(INC, edits), "a = 1\n  @import 'EXT:x/y.typoscript'\n");
    }

    #[test]
    fn ts12_no_action_off_the_line_or_with_condition() {
        let d = doc("/p/a.typoscript", "typoscript", INC);
        assert!(code_actions(&d, Range::new(pos(0, 0), pos(0, 2))).is_empty());
        let c = doc(
            "/p/a.typoscript",
            "typoscript",
            "<INCLUDE_TYPOSCRIPT: source=\"FILE:EXT:x/y.typoscript\" condition=\"[a]\">\n",
        );
        assert!(code_actions(&c, Range::new(pos(0, 3), pos(0, 3))).is_empty());
    }

    /// Review of PR l0ng-ai/openidea-plugins#448: `@import` cannot load these targets as they
    /// are, so the action would silently drop the included TypoScript.
    #[test]
    fn ts12_no_action_when_a_file_must_be_moved_or_renamed() {
        for source in [
            "FILE:EXT:e/Configuration/TypoScript/setup.txt",
            "FILE:./fileadmin/templates/setup.typoscript",
            "DIR:EXT:e/Configuration/TypoScript/",
        ] {
            let text = format!("<INCLUDE_TYPOSCRIPT: source=\"{source}\">\n");
            let d = doc("/p/a.typoscript", "typoscript", &text);
            let got = code_actions(&d, Range::new(pos(0, 3), pos(0, 3)));
            assert!(got.is_empty(), "{source}: {got:?}");
        }
    }

    const COMPOSER: &str = r#"{"name":"v/my-ext","type":"typo3-cms-extension","extra":{"typo3/cms":{"extension-key":"my_ext"}}}"#;

    fn project() -> MockHost {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/my_ext/composer.json", COMPOSER);
        mock.add_file("/p/site/constants.typoscript", "site.name = Demo\n");
        mock.add_file(
            "/p/site/setup.typoscript",
            "lib.a = TEXT\nlib.a.value = {$site.name}\n",
        );
        mock.add_file("/p/site/more.typoscript", "lib.a.value = other\n");
        mock
    }

    #[test]
    fn ts10_hover_constant_shows_value_and_file() {
        let _m = project();
        let d = doc(
            "/p/site/setup.typoscript",
            "typoscript",
            "lib.a = TEXT\nlib.a.value = {$site.name}\n",
        );
        let h = hover(&d, pos(1, 16)).expect("hover");
        assert!(h.markdown.contains("site.name"), "{}", h.markdown);
        assert!(h.markdown.contains("= Demo"), "{}", h.markdown);
        assert!(
            h.markdown.contains("/p/site/constants.typoscript"),
            "{}",
            h.markdown
        );
    }

    #[test]
    fn ts10_hover_path_lists_operator_value_and_places() {
        let _m = project();
        let d = doc(
            "/p/site/setup.typoscript",
            "typoscript",
            "lib.a = TEXT\nlib.a.value = {$site.name}\n",
        );
        let h = hover(&d, pos(1, 7)).expect("hover");
        assert!(h.markdown.contains("`lib.a.value`"), "{}", h.markdown);
        assert!(h.markdown.contains("`= other`"), "{}", h.markdown);
        assert!(
            h.markdown.contains("/p/site/more.typoscript:1"),
            "{}",
            h.markdown
        );
        assert!(
            h.markdown.contains("/p/site/setup.typoscript:2"),
            "{}",
            h.markdown
        );
    }

    #[test]
    fn ts5_hover_on_a_known_property_shows_its_description() {
        let _mock = project();
        let d = doc(
            "/p/site/x.typoscript",
            "typoscript",
            "lib.a.value = 1\nlib.a.nope = 1\n",
        );
        let h = hover(&d, pos(0, 7)).expect("hover");
        assert!(h.markdown.contains("Reference"), "{}", h.markdown);
        assert!(h.markdown.contains("lib.a.value"), "{}", h.markdown);
        let h = hover(&d, pos(1, 7)).expect("hover");
        assert!(!h.markdown.contains("Reference"), "{}", h.markdown);
        let ts = doc("/p/c.tsconfig", "tsconfig", "mod.web_list.hideTables = x\n");
        let h = hover(&ts, pos(0, 14)).expect("hover");
        assert!(h.markdown.contains("Reference"), "{}", h.markdown);
    }

    #[test]
    fn ts10_hover_path_is_capped_at_five_places() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        for i in 0..8 {
            mock.add_file(&format!("/p/s/{i}.typoscript"), "x.y = 1\n");
        }
        let d = doc("/p/s/0.typoscript", "typoscript", "x.y = 1\n");
        let h = hover(&d, pos(0, 2)).expect("hover");
        assert_eq!(
            h.markdown.matches("typoscript:1").count(),
            5,
            "{}",
            h.markdown
        );
    }

    #[test]
    fn ts10_hover_ext_reference_shows_resolved_path() {
        let _m = project();
        let d = doc(
            "/p/site/setup.typoscript",
            "typoscript",
            "a = EXT:my_ext/Resources/x.png\n",
        );
        let h = hover(&d, pos(0, 8)).expect("hover");
        assert!(
            h.markdown.contains("/p/packages/my_ext/Resources/x.png"),
            "{}",
            h.markdown
        );
    }

    #[test]
    fn ts10_hover_elsewhere_is_none() {
        let _m = project();
        let d = doc("/p/site/setup.typoscript", "typoscript", "a = 1\n\n");
        assert!(hover(&d, pos(1, 0)).is_none());
        let t = doc("/p/a.txt", "text", "a = 1\n");
        assert!(hover(&t, pos(0, 0)).is_none());
    }
}

#[cfg(test)]
mod real_tree {
    use super::*;
    use openidea_plugin::mock::MockHost;
    use std::time::Instant;

    /// Counts and timings only. Skips when `T3_PROJECT_ROOT` is unset.
    #[test]
    #[ignore]
    fn real_tree_hover_and_format() {
        let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
            return;
        };
        let mock = MockHost::install();
        mock.set_project_root(Some(&root));
        let mut files = Vec::new();
        let mut stack = vec![std::path::PathBuf::from(&root)];
        while let Some(dir) = stack.pop() {
            let Ok(rd) = std::fs::read_dir(&dir) else {
                continue;
            };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name().to_string_lossy().to_string();
                if p.is_dir() {
                    if !matches!(name.as_str(), ".git" | "node_modules" | "vendor" | "var") {
                        stack.push(p);
                    }
                } else if name.ends_with(".typoscript") || name == "composer.json" {
                    files.push(p);
                }
            }
        }
        let (mut ts_files, mut edits, mut hovers, mut lines) = (0, 0, 0, 0);
        let mut docs = Vec::new();
        for p in &files {
            let Ok(text) = std::fs::read_to_string(p) else {
                continue;
            };
            let path = p.to_string_lossy().to_string();
            mock.add_file(&path, &text);
            if path.ends_with(".typoscript") {
                docs.push((path, text));
            }
        }
        let t = Instant::now();
        for (path, text) in &docs {
            let d = Document {
                path: path.clone(),
                language: "typoscript".into(),
                version: 1,
                text: text.clone(),
            };
            ts_files += 1;
            edits += format(
                &d,
                None,
                FormatOptions {
                    tab_size: 2,
                    insert_spaces: true,
                },
            )
            .unwrap()
            .len();
        }
        let fmt = t.elapsed();
        let t = Instant::now();
        let mut worst = std::time::Duration::ZERO;
        for (path, text) in docs.iter().take(200) {
            let d = Document {
                path: path.clone(),
                language: "typoscript".into(),
                version: 1,
                text: text.clone(),
            };
            for (n, l) in text.lines().enumerate() {
                if l.trim().is_empty() || l.trim_start().starts_with('#') {
                    continue;
                }
                let col = (l.len() - l.trim_start().len()) as u32;
                let s = Instant::now();
                hovers += usize::from(
                    hover(
                        &d,
                        Position {
                            line: n as u32,
                            character: col,
                        },
                    )
                    .is_some(),
                );
                worst = worst.max(s.elapsed());
                lines += 1;
                if lines % 50 == 0 {
                    break;
                }
            }
        }
        println!(
            "typoscript files {ts_files}, format edits {edits} in {fmt:?}; hover tried {lines}, answered {hovers}, total {:?}, worst {worst:?}",
            t.elapsed()
        );
    }
}
