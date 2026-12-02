//! Line-oriented parser. TypoScript is line based, so one pass over the lines
//! with a small state machine is enough.

use crate::*;

struct Open {
    path: String,
    start: usize,
    header: Range<usize>,
    symbol: usize,
}

struct Multi {
    entry: usize,
    start: usize,
    value_start: usize,
}

fn join(base: &str, rest: &str) -> String {
    match (base.is_empty(), rest.is_empty()) {
        (true, _) => rest.to_string(),
        (_, true) => base.to_string(),
        _ => format!("{base}.{rest}"),
    }
}

/// Trim ASCII/Unicode whitespace of `text[a..b]`, returning absolute offsets.
fn trim(text: &str, a: usize, b: usize) -> Range<usize> {
    let s = &text[a..b];
    let t = s.trim_start();
    let start = a + (s.len() - t.len());
    start..start + t.trim_end().len()
}

/// Value looks like a content object name: `TEXT`, `COA_INT`, `FLUIDTEMPLATE`.
/// shortcut: uppercase heuristic (also matches `ON`, `NO`), the caller may filter.
fn is_object_type(v: &str) -> bool {
    v.len() >= 2
        && v.starts_with(|c: char| c.is_ascii_uppercase())
        && v.chars()
            .all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '_')
}

pub(crate) fn parse_text(text: &str, kind: SourceKind) -> Parsed {
    let mut p = Parsed::default();
    let len = text.len();
    let mut stack: Vec<Open> = Vec::new();
    let mut cond: Option<(usize, usize)> = None; // (start, end of last nonblank line)
    let mut comment: Option<usize> = None;
    let mut multi: Option<Multi> = None;
    let mut pos = 0;

    while pos < len {
        let nl = text[pos..].find('\n').map(|i| pos + i);
        let next = nl.map_or(len, |i| i + 1);
        let mut end = nl.unwrap_or(len);
        if end > pos && text.as_bytes()[end - 1] == b'\r' {
            end -= 1;
        }
        let lead = text[pos..end].len() - text[pos..end].trim_start().len();
        let tend = pos + text[pos..end].trim_end().len();
        let ind = pos..pos + lead;
        let depth = stack.len();
        let line = |formattable: bool, depth: usize| LineInfo {
            indent: ind.clone(),
            depth,
            formattable,
        };

        // Inside a multi-line value.
        if let Some(m) = &multi {
            if text[pos + lead..end].starts_with(')') {
                let mut ve = pos;
                if ve > m.value_start && text.as_bytes()[ve - 1] == b'\n' {
                    ve -= 1;
                }
                if ve > m.value_start && text.as_bytes()[ve - 1] == b'\r' {
                    ve -= 1;
                }
                let vr = m.value_start..ve.max(m.value_start);
                let e = &mut p.entries[m.entry];
                e.value = text[vr.clone()].to_string();
                e.value_range = vr.clone();
                if !vr.is_empty() {
                    p.tokens.push(Token {
                        range: vr,
                        kind: TokenKind::Value,
                        known: false,
                    });
                }
                p.tokens.push(Token {
                    range: pos + lead..pos + lead + 1,
                    kind: TokenKind::Brace,
                    known: false,
                });
                p.folds.push(Fold {
                    range: m.start..pos + lead + 1,
                    kind: FoldKind::MultiLine,
                });
                if cond.is_some() {
                    cond = cond.map(|(s, _)| (s, tend));
                }
                multi = None;
            }
            p.lines.push(line(false, depth));
            pos = next;
            continue;
        }

        // Inside a block comment.
        if let Some(cs) = comment {
            if let Some(i) = text[pos..end].find("*/") {
                let ce = pos + i + 2;
                p.tokens.push(Token {
                    range: cs..ce,
                    kind: TokenKind::Comment,
                    known: false,
                });
                p.folds.push(Fold {
                    range: cs..ce,
                    kind: FoldKind::Comment,
                });
                comment = None;
                if cond.is_some() {
                    cond = cond.map(|(s, _)| (s, tend));
                }
            }
            p.lines.push(line(false, depth));
            pos = next;
            continue;
        }

        let s = pos + lead;
        let body = &text[s..end];
        if body.trim().is_empty() {
            p.lines.push(line(false, depth));
            pos = next;
            continue;
        }
        let mut fmt_depth = depth;

        if body.starts_with('#') || body.starts_with("//") {
            p.tokens.push(Token {
                range: s..tend,
                kind: TokenKind::Comment,
                known: false,
            });
        } else if body.starts_with("/*") {
            match body.split_at(2).1.find("*/") {
                Some(i) => {
                    p.tokens.push(Token {
                        range: s..s + 2 + i + 2,
                        kind: TokenKind::Comment,
                        known: false,
                    });
                }
                None => comment = Some(s),
            }
        } else if body.starts_with('[') {
            fmt_depth = 0;
            p.tokens.push(Token {
                range: s..tend,
                kind: TokenKind::Condition,
                known: false,
            });
            if let Some((cs, ce)) = cond.take() {
                add_cond_fold(&mut p, text, cs, ce);
            }
            let t = text[s..tend].to_ascii_uppercase();
            if t != "[END]" && t != "[GLOBAL]" {
                cond = Some((s, tend));
            }
        } else if body.starts_with('}') {
            p.tokens.push(Token {
                range: s..s + 1,
                kind: TokenKind::Brace,
                known: false,
            });
            match stack.pop() {
                Some(o) => {
                    p.symbols[o.symbol].range = o.start..s + 1;
                    p.folds.push(Fold {
                        range: o.start..s + 1,
                        kind: FoldKind::Block,
                    });
                }
                None => p.diagnostics.push(Diagnostic {
                    range: s..s + 1,
                    severity: Severity::Error,
                    code: "TS002",
                    message: "Closing brace without an open block".into(),
                }),
            }
            fmt_depth = stack.len();
        } else if body.starts_with("@import") {
            p.tokens.push(Token {
                range: s..tend,
                kind: TokenKind::Import,
                known: false,
            });
            let after = s + "@import".len();
            let q = text[after..tend].find(['\'', '"']).map(|i| after + i);
            let target = q.and_then(|q| {
                let quote = text.as_bytes()[q] as char;
                text[q + 1..tend].find(quote).map(|j| q + 1..q + 1 + j)
            });
            match target {
                Some(r) => p.imports.push(Import {
                    target: text[r.clone()].to_string(),
                    target_range: r,
                    line_range: s..tend,
                    deprecated: false,
                }),
                None => p.diagnostics.push(Diagnostic {
                    range: s..tend,
                    severity: Severity::Error,
                    code: "TS005",
                    message: "@import needs a quoted target".into(),
                }),
            }
        } else if body.starts_with("<INCLUDE_TYPOSCRIPT") {
            p.tokens.push(Token {
                range: s..tend,
                kind: TokenKind::Import,
                known: false,
            });
            if let Some(i) = text[s..tend].find("source=\"") {
                let a = s + i + "source=\"".len();
                if let Some(j) = text[a..tend].find('"') {
                    p.imports.push(Import {
                        target: text[a..a + j].to_string(),
                        target_range: a..a + j,
                        line_range: s..tend,
                        deprecated: true,
                    });
                }
            }
        } else {
            statement(
                &mut p, text, kind, s, end, tend, pos, &mut stack, &mut multi,
            );
        }

        if cond.is_some() && comment.is_none() && multi.is_none() {
            cond = cond.map(|(s0, _)| (s0, tend));
        }
        p.lines.push(line(true, fmt_depth));
        pos = next;
    }

    if let Some(cs) = comment {
        p.tokens.push(Token {
            range: cs..len,
            kind: TokenKind::Comment,
            known: false,
        });
        p.folds.push(Fold {
            range: cs..len,
            kind: FoldKind::Comment,
        });
        p.diagnostics.push(Diagnostic {
            range: cs..(cs + 2).min(len),
            severity: Severity::Error,
            code: "TS006",
            message: "Comment is never closed".into(),
        });
    }
    if let Some(m) = multi {
        let e = &mut p.entries[m.entry];
        e.value_range = m.value_start.min(len)..len;
        e.value = text[e.value_range.clone()].to_string();
        let r = e.path_range.clone();
        p.folds.push(Fold {
            range: m.start..len,
            kind: FoldKind::MultiLine,
        });
        p.diagnostics.push(Diagnostic {
            range: r,
            severity: Severity::Error,
            code: "TS004",
            message: "Multi-line value is never closed with )".into(),
        });
    }
    for o in stack {
        p.symbols[o.symbol].range = o.start..len;
        p.folds.push(Fold {
            range: o.start..len,
            kind: FoldKind::Block,
        });
        p.diagnostics.push(Diagnostic {
            range: o.header,
            severity: Severity::Error,
            code: "TS001",
            message: "Block is never closed with }".into(),
        });
    }
    if let Some((cs, ce)) = cond {
        add_cond_fold(&mut p, text, cs, ce);
    }
    p.tokens.sort_by_key(|t| t.range.start);
    p.folds
        .sort_by_key(|f| (f.range.start, std::cmp::Reverse(f.range.end)));
    p
}

fn add_cond_fold(p: &mut Parsed, text: &str, start: usize, end: usize) {
    if text[start..end].contains('\n') {
        p.folds.push(Fold {
            range: start..end,
            kind: FoldKind::Condition,
        });
    }
}

/// Handle `path op value`, `path {`, `path (`.
#[allow(clippy::too_many_arguments)]
fn statement(
    p: &mut Parsed,
    text: &str,
    kind: SourceKind,
    s: usize,
    end: usize,
    tend: usize,
    line_start: usize,
    stack: &mut Vec<Open>,
    multi: &mut Option<Multi>,
) {
    let bytes = text.as_bytes();
    let mut pe = s;
    for (i, c) in text[s..end].char_indices() {
        if c.is_whitespace()
            || matches!(c, '=' | '<' | '>' | '{' | '(')
            || (c == ':' && bytes.get(s + i + 1) == Some(&b'='))
        {
            break;
        }
        pe = s + i + c.len_utf8();
    }
    if pe == s {
        return; // line starts with an operator: nothing unambiguous to say
    }
    if &text[s..pe] == "*/" {
        p.diagnostics.push(Diagnostic {
            range: s..pe,
            severity: Severity::Warning,
            code: "TS007",
            message:
                "`*/` closes no comment: the `/*` is missing or the comment was already closed"
                    .into(),
        });
        return;
    }
    let prefix = stack.last().map(|o| o.path.clone()).unwrap_or_default();
    let path_range = s..pe;
    let full = join(&prefix, &text[path_range.clone()]);
    p.paths.push(PathRef {
        range: path_range.clone(),
        base: prefix.clone(),
    });
    p.tokens.push(Token {
        range: path_range.clone(),
        kind: TokenKind::PropertyPath,
        known: false,
    });

    let rs = pe + text[pe..end].len() - text[pe..end].trim_start().len();
    let rest = &text[rs..tend.max(rs)];
    let (op, oplen) = if rest.starts_with("=<") || rest.starts_with("<=") {
        (Some(Operator::Reference), 2)
    } else if rest.starts_with(":=") {
        (Some(Operator::Modify), 2)
    } else if rest.starts_with('=') {
        (Some(Operator::Assign), 1)
    } else if rest.starts_with('<') {
        (Some(Operator::Copy), 1)
    } else if rest.starts_with('>') {
        (Some(Operator::Unset), 1)
    } else if rest.starts_with('(') {
        (Some(Operator::MultiLine), 1)
    } else if rest.starts_with('{') {
        (None, 1)
    } else {
        p.diagnostics.push(Diagnostic {
            range: path_range,
            severity: Severity::Error,
            code: "TS003",
            message: "Missing operator after property path".into(),
        });
        return;
    };
    let opr = rs..rs + oplen;
    let kind_tok = if op.is_some_and(|o| o == Operator::MultiLine) || op.is_none() {
        TokenKind::Brace
    } else {
        TokenKind::Operator
    };
    p.tokens.push(Token {
        range: opr.clone(),
        kind: kind_tok,
        known: false,
    });

    let Some(op) = op else {
        let symbol = p.symbols.len();
        p.symbols.push(Symbol {
            name: text[path_range.clone()].to_string(),
            path: full.clone(),
            depth: stack.len(),
            name_range: path_range.clone(),
            range: line_start..line_start,
        });
        stack.push(Open {
            path: full,
            start: s,
            header: path_range,
            symbol,
        });
        return;
    };

    let vr = trim(text, opr.end, tend.max(opr.end));
    let value = text[vr.clone()].to_string();
    let mut source = None;
    match op {
        Operator::Copy | Operator::Reference => {
            let (base, a, written) = match value.strip_prefix('.') {
                Some(r) => (prefix.clone(), vr.start + 1, r),
                None => (String::new(), vr.start, value.as_str()),
            };
            source = Some(join(&base, written));
            p.paths.push(PathRef {
                range: a..vr.end,
                base,
            });
            p.tokens.push(Token {
                range: vr.clone(),
                kind: TokenKind::PropertyPath,
                known: false,
            });
        }
        Operator::Assign | Operator::Modify => {
            if !vr.is_empty() {
                let k = if op == Operator::Assign && is_object_type(&value) {
                    TokenKind::ObjectType
                } else {
                    TokenKind::Value
                };
                value_tokens(p, text, &vr, k);
            }
        }
        Operator::MultiLine | Operator::Unset => {}
    }
    p.entries.push(Entry {
        path: full,
        operator: op,
        value,
        source,
        path_range,
        value_range: if op == Operator::MultiLine {
            end..end
        } else {
            vr
        },
        kind,
    });
    if op == Operator::MultiLine {
        let mut v = end;
        if text[v..].starts_with("\r\n") {
            v += 2;
        } else if text[v..].starts_with('\n') || text[v..].starts_with('\r') {
            v += 1;
        }
        *multi = Some(Multi {
            entry: p.entries.len() - 1,
            start: s,
            value_start: v,
        });
    }
}

/// Push `kind` tokens for `range`, with a ConstantRef token for each `{$...}`.
fn value_tokens(p: &mut Parsed, text: &str, range: &Range<usize>, kind: TokenKind) {
    let mut at = range.start;
    let push = |p: &mut Parsed, a: usize, b: usize, k: TokenKind| {
        if a < b {
            p.tokens.push(Token {
                range: a..b,
                kind: k,
                known: false,
            });
        }
    };
    while let Some(i) = text[at..range.end].find("{$") {
        let a = at + i;
        let Some(j) = text[a..range.end].find('}') else {
            break;
        };
        push(p, at, a, kind);
        push(p, a, a + j + 1, TokenKind::ConstantRef);
        at = a + j + 1;
    }
    push(p, at, range.end, kind);
}
