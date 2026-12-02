//! FL-1 and FL-7: semantic tokens and rewrite intentions for Fluid templates.
//!
//! A document is a Fluid template when its language is `html` and its path contains
//! `/Resources/Private/` or its text contains `xmlns:f=` or `{namespace `.
//!
//! # What XC-2 requires (measure in the real IDE)
//!
//! The built-in HTML language server also looks at Fluid templates. It may flag Fluid
//! constructs it does not know, mostly inside attribute values and around tags:
//! `<a href="{f:uri.page(pageUid: 1)}">`, `<input value="{f:if(condition: x, then: 'a')}">`,
//! `class="{item.class}"`, unknown tags such as `<f:for each="{items}" as="i">`, and
//! unknown attributes such as `f:if="..."` or `data-foo="{bar}"`. To close XC-2, open a
//! template with each of those constructs and note which ones the HTML server underlines
//! (diagnostics or validation errors) while `semantic_tokens` colours them. Report the
//! constructs that are flagged; the coordinator then decides whether to suppress them.
//!
//! `shortcut:` nothing is cached; `scan_inline` runs on every request. Add a cache keyed by
//! `Document::version` if the real-tree timing test shows templates over 10 ms.

// Not wired into the plugin traits yet (the coordinator does it); drop this then.

use std::ops::Range as Bytes;

use openidea_plugin::providers::CodeAction;
use openidea_plugin::semantic_tokens::{Document, SemanticToken, TokenKind};
use openidea_plugin::{Position, Range, TextEdit, text};
use t3idea_fluid::{
    Namespaces, TextEdit as ByteEdit, TokenKind as Fluid, comment_to_fluid, inline_to_tag,
    scan_inline, tag_to_inline,
};

/// Most tokens returned for one document.
const MAX_TOKENS: usize = 65_536;

/// True when `doc` is a Fluid template (see the module doc).
pub fn is_fluid_template(doc: &Document) -> bool {
    doc.language == "html"
        && (doc.path.contains("/Resources/Private/")
            || doc.text.contains("xmlns:f=")
            || doc.text.contains("{namespace "))
}

fn kind_of(k: Fluid) -> Option<TokenKind> {
    match k {
        Fluid::Variable => Some(TokenKind::Variable),
        Fluid::Property => Some(TokenKind::Property),
        Fluid::ViewHelper => Some(TokenKind::Function),
        Fluid::ArgumentName => Some(TokenKind::Parameter),
        Fluid::String => Some(TokenKind::String),
        Fluid::Number => Some(TokenKind::Number),
        Fluid::Operator | Fluid::Pipe => Some(TokenKind::Operator),
        Fluid::Brace | Fluid::Paren => None,
    }
}

/// FL-1: semantic tokens of the inline expressions of a Fluid template.
///
/// Input: a document. Output: tokens in source order, one per line segment (a token that
/// spans lines is split), UTF-16 columns, at most 65,536. Empty for other documents.
pub fn semantic_tokens(doc: &Document) -> Vec<SemanticToken> {
    if !is_fluid_template(doc) {
        return Vec::new();
    }
    let src = doc.text.as_str();
    // Byte offset where each line starts; lets us avoid rescanning from the top per token.
    let mut starts = vec![0usize];
    starts.extend(src.match_indices('\n').map(|(i, _)| i + 1));
    // Tokens come in source order, so keep the last (byte, position) and only measure
    // the gap; a fresh line is measured with the SDK helper.
    let mut last: (usize, Position) = (0, Position::new(0, 0));
    let mut pos = |at: usize| {
        let line = starts.partition_point(|&s| s <= at) - 1;
        let p = if last.0 <= at && last.1.line as usize == line {
            let gap: u32 = src[last.0..at].chars().map(|c| c.len_utf16() as u32).sum();
            Position::new(last.1.line, last.1.character + gap)
        } else {
            let col = text::position(&src[starts[line]..], at - starts[line]).character;
            Position::new(line as u32, col)
        };
        last = (at, p);
        p
    };
    let mut out = Vec::new();
    for tok in scan_inline(src) {
        let Some(kind) = kind_of(tok.kind) else {
            continue;
        };
        let mut from = tok.range.start;
        for piece in src[tok.range.clone()].split('\n') {
            let seg = piece.trim_end_matches('\r');
            if !seg.is_empty() {
                out.push(SemanticToken::new(
                    Range::new(pos(from), pos(from + seg.len())),
                    kind,
                ));
                if out.len() >= MAX_TOKENS {
                    return out;
                }
            }
            from += piece.len() + 1;
        }
    }
    out
}

fn lsp_edit(src: &str, e: &ByteEdit) -> TextEdit {
    let r: &Bytes<usize> = &e.range;
    TextEdit {
        range: Range::new(text::position(src, r.start), text::position(src, r.end)),
        text: e.new_text.clone(),
    }
}

/// FL-7: rewrite intentions when `selection.start` is on a Fluid construct.
///
/// Input: a document and the editor selection. Output: zero or more actions of kind
/// `refactor.rewrite` (inline to tag, tag to inline, HTML comment to `<f:comment>`).
pub fn code_actions(doc: &Document, selection: Range) -> Vec<CodeAction> {
    if !is_fluid_template(doc) {
        return Vec::new();
    }
    let Some(at) = text::offset(&doc.text, selection.start) else {
        return Vec::new();
    };
    let ns = Namespaces::resolve(&doc.text, &[]);
    [
        ("Convert to tag syntax", inline_to_tag(&doc.text, at)),
        ("Convert to inline syntax", tag_to_inline(&doc.text, at)),
        (
            "Convert HTML comment to <f:comment>",
            comment_to_fluid(&doc.text, at, &ns),
        ),
    ]
    .into_iter()
    .filter_map(|(title, e)| {
        let e = e?;
        Some(CodeAction {
            title: title.to_string(),
            kind: Some("refactor.rewrite".to_string()),
            preferred: false,
            edits: vec![(doc.path.clone(), vec![lsp_edit(&doc.text, &e)])],
            data: None,
        })
    })
    .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    fn doc(path: &str, language: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: language.into(),
            version: 1,
            text: text.into(),
        }
    }

    fn tpl(text: &str) -> Document {
        doc("/p/Resources/Private/Templates/A.html", "html", text)
    }

    fn rng(l1: u32, c1: u32, l2: u32, c2: u32) -> Range {
        Range::new(Position::new(l1, c1), Position::new(l2, c2))
    }

    fn apply(src: &str, e: &TextEdit) -> String {
        let a = text::offset(src, e.range.start).unwrap();
        let b = text::offset(src, e.range.end).unwrap();
        format!("{}{}{}", &src[..a], e.text, &src[b..])
    }

    #[test]
    fn detects_fluid_templates() {
        assert!(is_fluid_template(&tpl("x")));
        assert!(is_fluid_template(&doc(
            "/a.html",
            "html",
            "<html xmlns:f=\"u\">"
        )));
        assert!(is_fluid_template(&doc(
            "/a.html",
            "html",
            "{namespace x=A\\B}"
        )));
        assert!(!is_fluid_template(&doc("/a.html", "html", "<p>{a}</p>")));
        assert!(!is_fluid_template(&doc(
            "/Resources/Private/a.txt",
            "text",
            "{a}"
        )));
    }

    #[test]
    fn fl1_maps_kinds() {
        let d = tpl("{f:if(condition: a.b, then: 'x', else: 3) -> f:format.raw()}");
        let kinds: Vec<_> = semantic_tokens(&d).iter().map(|t| t.kind).collect();
        for k in [
            TokenKind::Function,
            TokenKind::Parameter,
            TokenKind::Variable,
            TokenKind::Property,
            TokenKind::String,
            TokenKind::Number,
            TokenKind::Operator,
        ] {
            assert!(kinds.contains(&k), "{k:?} missing in {kinds:?}");
        }
        assert_eq!(kinds.len(), 10, "{kinds:?}");
    }

    #[test]
    fn fl1_utf16_columns_after_an_emoji() {
        // The emoji is 2 UTF-16 units (4 UTF-8 bytes).
        let d = tpl("😀 {name}");
        let t = semantic_tokens(&d);
        assert_eq!(t.len(), 1);
        assert_eq!(t[0].kind, TokenKind::Variable);
        assert_eq!(t[0].range, rng(0, 4, 0, 8));
    }

    #[test]
    fn fl1_multi_line_expression_is_split() {
        let d = tpl("<p>\n{f:if(condition: 'a\nb',\n  then: x)}</p>");
        let t = semantic_tokens(&d);
        let s: Vec<_> = t
            .iter()
            .filter(|t| t.kind == TokenKind::String)
            .map(|t| t.range)
            .collect();
        assert_eq!(s, [rng(1, 17, 1, 19), rng(2, 0, 2, 2)]);
        assert!(t.iter().all(|t| t.range.start.line == t.range.end.line));
    }

    #[test]
    fn fl1_crlf_does_not_leak_into_tokens() {
        let d = tpl("{f:if(a: 'x\r\ny')}");
        let s: Vec<_> = semantic_tokens(&d)
            .into_iter()
            .filter(|t| t.kind == TokenKind::String)
            .map(|t| t.range)
            .collect();
        assert_eq!(s, [rng(0, 9, 0, 11), rng(1, 0, 1, 2)]);
    }

    #[test]
    fn fl1_ignores_non_fluid_html() {
        assert!(semantic_tokens(&doc("/a.html", "html", "<p>{a}</p>")).is_empty());
    }

    #[test]
    fn fl1_caps_at_65536_tokens() {
        let d = tpl(&"{a}".repeat(70_000));
        assert_eq!(semantic_tokens(&d).len(), 65_536);
    }

    #[test]
    fn fl7_inline_to_tag_action() {
        let src = "a {f:translate(key: 'hello')} b";
        let acts = code_actions(&tpl(src), rng(0, 6, 0, 6));
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].title, "Convert to tag syntax");
        assert_eq!(acts[0].kind.as_deref(), Some("refactor.rewrite"));
        let (path, edits) = &acts[0].edits[0];
        assert_eq!(path, "/p/Resources/Private/Templates/A.html");
        assert_eq!(apply(src, &edits[0]), "a <f:translate key=\"hello\" /> b");
    }

    #[test]
    fn fl7_tag_to_inline_action_with_utf16_edit() {
        let src = "😀 <f:translate key=\"hello\" /> y";
        let acts = code_actions(&tpl(src), rng(0, 6, 0, 6));
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].title, "Convert to inline syntax");
        let e = &acts[0].edits[0].1[0];
        assert_eq!(e.range, rng(0, 3, 0, 30));
        assert_eq!(apply(src, e), "😀 {f:translate(key: 'hello')} y");
    }

    #[test]
    fn fl7_comment_action() {
        let src = "a <!-- hi --> b";
        let acts = code_actions(&tpl(src), rng(0, 7, 0, 7));
        assert_eq!(acts.len(), 1);
        assert_eq!(acts[0].title, "Convert HTML comment to <f:comment>");
        assert_eq!(
            apply(src, &acts[0].edits[0].1[0]),
            "a <f:comment> hi </f:comment> b"
        );
    }

    #[test]
    fn fl7_nothing_off_construct_or_in_plain_html() {
        assert!(code_actions(&tpl("a {f:debug()} b"), rng(0, 0, 0, 0)).is_empty());
        let plain = doc("/a.html", "html", "{f:debug()}");
        assert!(code_actions(&plain, rng(0, 3, 0, 3)).is_empty());
    }

    /// Real-tree smoke test: counts and timings only, never content.
    /// Run: `T3_PROJECT_ROOT=... cargo test --release fluid_tokens -- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_tree_semantic_tokens() {
        use std::time::Instant;
        let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
            eprintln!("T3_PROJECT_ROOT unset, skipping");
            return;
        };
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                if p.is_dir() {
                    let n = e.file_name();
                    if n != ".git" && n != "node_modules" && n != "vendor" {
                        walk(&p, out);
                    }
                } else if p.extension().is_some_and(|x| x == "html")
                    && p.to_string_lossy().contains("/Resources/Private/")
                {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(std::path::Path::new(&root), &mut files);
        let (mut total, mut slowest, mut over10, mut templates) = (0usize, 0u128, 0usize, 0usize);
        for f in &files {
            let Ok(text) = std::fs::read_to_string(f) else {
                continue;
            };
            let d = doc(&f.to_string_lossy(), "html", &text);
            let t0 = Instant::now();
            let n = semantic_tokens(&d).len();
            let us = t0.elapsed().as_micros();
            templates += 1;
            total += n;
            slowest = slowest.max(us);
            if us > 10_000 {
                over10 += 1;
            }
        }
        eprintln!("templates={templates} tokens={total} slowest_us={slowest} over_10ms={over10}");
    }
}
