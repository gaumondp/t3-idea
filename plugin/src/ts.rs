//! Glue between `t3idea-typoscript` (byte ranges, own types) and the OpenIDEA
//! `syntax-provider` types. No logic of its own beyond type mapping.

use openidea_plugin::syntax::{Fold, FoldKind, Highlight, Symbol, SymbolKind, Token};
use openidea_plugin::{Diagnostic, Range, Severity, text};
use t3idea_typoscript as ts;

/// Source kind for a language id of the plugin definition.
fn source_kind(language: &str) -> ts::SourceKind {
    if language == "tsconfig" {
        ts::SourceKind::TsConfig
    } else {
        ts::SourceKind::Setup
    }
}

/// 0-based line of a byte offset.
fn line_of(text: &str, offset: usize) -> u32 {
    text.as_bytes()[..offset.min(text.len())]
        .iter()
        .filter(|&&b| b == b'\n')
        .count() as u32
}

/// Highlight tokens of a TypoScript or TSconfig document.
/// `language` is the language id of the plugin definition (`typoscript` or `tsconfig`).
pub fn highlights(language: &str, text: &str) -> Vec<Token> {
    let mut tokens: Vec<Token> = ts::parse(text, source_kind(language))
        .tokens
        .into_iter()
        .map(|t| Token {
            range: t.range,
            kind: match t.kind {
                ts::TokenKind::Comment => Highlight::Comment,
                ts::TokenKind::Operator => Highlight::Operator,
                ts::TokenKind::ConstantRef => Highlight::Constant,
                ts::TokenKind::ObjectType => Highlight::Type,
                ts::TokenKind::PropertyPath => Highlight::Property,
                ts::TokenKind::Value => Highlight::String,
                ts::TokenKind::Condition | ts::TokenKind::Import => Highlight::Keyword,
                ts::TokenKind::Brace => Highlight::Punctuation,
            },
        })
        .collect();
    tokens.sort_by_key(|t| t.range.start);
    tokens
}

/// Structure view: one symbol per `path { ... }` block, nested by depth.
pub fn outline(language: &str, text: &str) -> Vec<Symbol> {
    let mut out: Vec<Symbol> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (index in `out`, depth)
    for s in ts::parse(text, source_kind(language)).symbols {
        while stack.last().is_some_and(|&(_, depth)| depth >= s.depth) {
            stack.pop();
        }
        out.push(Symbol {
            name: s.name,
            detail: Some(s.path),
            kind: SymbolKind::Property,
            range: s.range,
            name_range: s.name_range,
            parent: stack.last().map(|&(index, _)| index),
        });
        stack.push((out.len() - 1, s.depth));
    }
    out
}

/// Folds for blocks, multi-line values, block comments and condition sections.
pub fn folding(language: &str, text: &str) -> Vec<Fold> {
    ts::parse(text, source_kind(language))
        .folds
        .into_iter()
        .filter_map(|f| {
            let start_line = line_of(text, f.range.start);
            let end_line = line_of(text, f.range.end.saturating_sub(1).max(f.range.start));
            (end_line > start_line).then_some(Fold {
                start_line,
                end_line,
                kind: match f.kind {
                    ts::FoldKind::Comment => FoldKind::Comment,
                    _ => FoldKind::Region,
                },
            })
        })
        .collect()
}

/// TS-11: problems found while typing, with LSP-style ranges.
pub fn diagnostics(language: &str, source: &str) -> Vec<Diagnostic> {
    ts::parse(source, source_kind(language))
        .diagnostics
        .into_iter()
        .map(|d| {
            let severity = match d.severity {
                ts::Severity::Error => Severity::Error,
                ts::Severity::Warning => Severity::Warning,
            };
            let range = Range {
                start: text::position(source, d.range.start),
                end: text::position(source, d.range.end),
            };
            Diagnostic::new(range, severity, d.message).code(d.code)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::syntax::{FoldKind, Highlight, SymbolKind};
    use openidea_plugin::{Position, Severity};

    #[test]
    fn ts11_unclosed_block_is_an_error_with_code_and_line_column() {
        let d = diagnostics("typoscript", "lib.a {\n  b = 1\n");
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].code.as_deref(), Some("TS001"));
        assert_eq!(d[0].severity, Severity::Error);
        assert_eq!(
            d[0].range.start,
            Position {
                line: 0,
                character: 0
            }
        );
    }

    #[test]
    fn ts11_clean_text_has_no_diagnostics_and_columns_are_utf16() {
        assert!(diagnostics("typoscript", "page = PAGE\n").is_empty());
        let d = diagnostics("typoscript", "t = é😀\n}\n");
        assert_eq!(d.len(), 1, "{d:?}");
        assert_eq!(d[0].code.as_deref(), Some("TS002"));
        assert_eq!(d[0].range.start.line, 1);
    }

    fn kinds_of(text: &str, language: &str) -> Vec<(String, Highlight)> {
        highlights(language, text)
            .into_iter()
            .map(|t| (text[t.range].to_string(), t.kind))
            .collect()
    }

    #[test]
    fn ts2_assignment_is_path_operator_object_type() {
        let got = kinds_of("page = PAGE\n", "typoscript");
        assert!(
            got.contains(&("page".into(), Highlight::Property)),
            "{got:?}"
        );
        assert!(got.contains(&("=".into(), Highlight::Operator)), "{got:?}");
        assert!(got.contains(&("PAGE".into(), Highlight::Type)), "{got:?}");
    }

    #[test]
    fn ts2_comment_constant_and_import() {
        let got = kinds_of(
            "# note\nlib.a = {$site.name}\n@import 'EXT:x/y.typoscript'\n",
            "typoscript",
        );
        assert!(
            got.iter()
                .any(|(t, k)| t.starts_with("# note") && *k == Highlight::Comment),
            "{got:?}"
        );
        assert!(
            got.contains(&("{$site.name}".into(), Highlight::Constant)),
            "{got:?}"
        );
        assert!(
            got.iter()
                .any(|(t, k)| t.starts_with("@import") && *k == Highlight::Keyword),
            "{got:?}"
        );
    }

    #[test]
    fn ts2_tokens_do_not_overlap() {
        let text = "lib.menu {\n  main = HMENU\n  main.special = list\n}\n[loginUser('*')]\n  a = b\n[END]\n";
        let mut tokens = highlights("typoscript", text);
        tokens.sort_by_key(|t| t.range.start);
        for pair in tokens.windows(2) {
            assert!(
                pair[0].range.end <= pair[1].range.start,
                "overlap: {pair:?}"
            );
        }
    }

    #[test]
    fn ts2_tsconfig_language_uses_tsconfig_source_kind() {
        let got = kinds_of("TCEMAIN.table.pages.disablePrependAtCopy = 1\n", "tsconfig");
        assert!(
            got.contains(&(
                "TCEMAIN.table.pages.disablePrependAtCopy".into(),
                Highlight::Property
            )),
            "{got:?}"
        );
    }

    #[test]
    fn ts3_outline_nests_blocks_with_parent_indices() {
        let symbols = outline(
            "typoscript",
            "lib.menu {\n  main {\n    x = 1\n  }\n}\nplugin.a {\n}\n",
        );
        let names: Vec<_> = symbols
            .iter()
            .map(|s| (s.name.as_str(), s.parent))
            .collect();
        assert_eq!(
            names,
            [("lib.menu", None), ("main", Some(0)), ("plugin.a", None)]
        );
        assert!(symbols.iter().all(|s| s.kind == SymbolKind::Property));
        assert_eq!(symbols[1].detail.as_deref(), Some("lib.menu.main"));
    }

    #[test]
    fn ts3_folds_use_zero_based_lines_and_skip_single_line_blocks() {
        let text = "a {\n  b = 1\n}\nc { d = 1 }\n/* x\n y */\n";
        let folds = folding("typoscript", text);
        assert!(
            folds.contains(&Fold {
                start_line: 0,
                end_line: 2,
                kind: FoldKind::Region
            }),
            "{folds:?}"
        );
        assert!(
            folds.contains(&Fold {
                start_line: 4,
                end_line: 5,
                kind: FoldKind::Comment
            }),
            "{folds:?}"
        );
        assert!(folds.iter().all(|f| f.end_line > f.start_line), "{folds:?}");
    }
}
