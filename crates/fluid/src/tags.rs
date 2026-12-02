use crate::Namespaces;
use crate::lex::{TokenKind, expressions, find, string_end};
use std::ops::Range;

/// Syntax form of a ViewHelper usage.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UsageForm {
    /// `<x:name ...>`.
    Tag,
    /// `{x:name(...)}`.
    Inline,
}

/// One argument of a ViewHelper usage.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ArgumentRef {
    /// Argument name.
    pub name: String,
    /// Byte range of the name.
    pub name_range: Range<usize>,
    /// Byte range of the value. Tag form: inside the attribute quotes. Inline
    /// form: the value expression, or the inside of the quotes when the value is
    /// a single quoted string. `None` for an attribute without value.
    pub value: Option<Range<usize>>,
    /// True when `value` is plain text (no `{...}` inside, not an expression),
    /// so it can be used as a name such as a partial name.
    pub literal: bool,
}

/// A ViewHelper usage in tag or inline form.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ViewHelperUsage {
    /// Tag or inline.
    pub form: UsageForm,
    /// Namespace prefix, for example `f`.
    pub prefix: String,
    /// Name without prefix, for example `format.html`.
    pub name: String,
    /// Byte range of `prefix:name`.
    pub range: Range<usize>,
    /// Byte range of `name` only.
    pub name_range: Range<usize>,
    /// Arguments in source order.
    pub arguments: Vec<ArgumentRef>,
    /// Byte range of the opening tag, or of `prefix:name(...)` for inline calls.
    pub span: Range<usize>,
}

impl ViewHelperUsage {
    /// PHP class names this usage may refer to, one per namespace of its prefix.
    ///
    /// Input: the resolved `ns`. Output: for example `format.html` in
    /// `TYPO3Fluid\Fluid\ViewHelpers` gives
    /// `TYPO3Fluid\Fluid\ViewHelpers\Format\HtmlViewHelper`. Empty if the prefix is unknown.
    pub fn class_candidates(&self, ns: &Namespaces) -> Vec<String> {
        let path: Vec<String> = self
            .name
            .split('.')
            .map(|seg| {
                let mut c = seg.chars();
                c.next()
                    .map(|f| f.to_uppercase().chain(c).collect())
                    .unwrap_or_default()
            })
            .collect();
        ns.get(&self.prefix)
            .iter()
            .map(|php| {
                format!(
                    "{}\\{}ViewHelper",
                    php.trim_end_matches('\\'),
                    path.join("\\")
                )
            })
            .collect()
    }

    /// The argument called `name`, if present.
    pub(crate) fn argument(&self, name: &str) -> Option<&ArgumentRef> {
        self.arguments.iter().find(|a| a.name == name)
    }
}

/// Longest opening tag we try to match.
/// shortcut: longer tags are not recognised, raise if real templates need it.
const MAX_TAG: usize = 32 * 1024;

pub(crate) struct Attr {
    pub name: Range<usize>,
    pub value: Option<Range<usize>>,
}

/// An opening tag found by [`scan_tags`].
pub(crate) struct RawTag {
    pub span: Range<usize>,
    pub name: Range<usize>,
    pub self_closing: bool,
    pub attrs: Vec<Attr>,
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

/// Find every opening tag (comments skipped). Attribute values may contain `>`.
pub(crate) fn scan_tags(text: &str) -> Vec<RawTag> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        if b[i] != b'<' {
            i += 1;
        } else if b[i..].starts_with(b"<!--") {
            i = find(b, i + 4, b"-->").map_or(b.len(), |e| e + 3);
        } else if let Some(t) = b
            .get(i + 1)
            .filter(|c| c.is_ascii_alphabetic())
            .and_then(|_| parse_tag(b, i))
        {
            i = t.span.end;
            out.push(t);
        } else {
            i += 1;
        }
    }
    out
}

fn parse_tag(b: &[u8], start: usize) -> Option<RawTag> {
    let limit = b.len().min(start + MAX_TAG);
    let mut i = start + 1;
    while i < limit && (b[i].is_ascii_alphanumeric() || matches!(b[i], b':' | b'.' | b'_' | b'-')) {
        i += 1;
    }
    let name = start + 1..i;
    let mut attrs = Vec::new();
    while i < limit {
        match b[i] {
            c if is_ws(c) => i += 1,
            b'>' => {
                return Some(RawTag {
                    span: start..i + 1,
                    name,
                    self_closing: false,
                    attrs,
                });
            }
            b'/' if b.get(i + 1) == Some(&b'>') => {
                return Some(RawTag {
                    span: start..i + 2,
                    name,
                    self_closing: true,
                    attrs,
                });
            }
            b'/' | b'"' | b'\'' | b'=' => i += 1,
            _ => {
                let mut j = i;
                while j < limit && !is_ws(b[j]) && !matches!(b[j], b'=' | b'>' | b'/') {
                    j += 1;
                }
                let mut k = j;
                while k < limit && is_ws(b[k]) {
                    k += 1;
                }
                let mut value = None;
                let mut next = j;
                if b.get(k) == Some(&b'=') {
                    k += 1;
                    while k < limit && is_ws(b[k]) {
                        k += 1;
                    }
                    match b.get(k) {
                        Some(&q @ (b'"' | b'\'')) if k < limit => {
                            let e = b[k + 1..limit].iter().position(|&c| c == q)? + k + 1;
                            value = Some(k + 1..e);
                            next = e + 1;
                        }
                        Some(_) if k < limit => {
                            let mut m = k;
                            while m < limit && !is_ws(b[m]) && b[m] != b'>' {
                                m += 1;
                            }
                            value = Some(k..m);
                            next = m;
                        }
                        _ => {}
                    }
                }
                attrs.push(Attr { name: i..j, value });
                i = next;
            }
        }
    }
    None
}

/// Split `prefix:name.sub` into its parts if it looks like a ViewHelper name.
fn split_name(full: &str) -> Option<(&str, &str)> {
    let (prefix, name) = full.split_once(':')?;
    let ok = !prefix.is_empty()
        && prefix
            .chars()
            .all(|c| c.is_ascii_alphanumeric() || matches!(c, '_' | '-'))
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
    ok.then_some((prefix, name))
}

/// List every ViewHelper usage of `text`, sorted by position.
///
/// Finds the tag form `<x:name.sub arg="..">` (closing tags and comments are not
/// usages) and the inline forms `{x:name.sub(arg: ..)}` and `{value -> x:name()}`.
/// The prefix is not checked against a namespace table: the caller filters.
pub fn find_viewhelpers(text: &str) -> Vec<ViewHelperUsage> {
    let mut out = Vec::new();
    for t in scan_tags(text) {
        let Some((prefix, name)) = split_name(&text[t.name.clone()]) else {
            continue;
        };
        let arguments = t
            .attrs
            .iter()
            .map(|a| ArgumentRef {
                name: text[a.name.clone()].to_string(),
                name_range: a.name.clone(),
                literal: a
                    .value
                    .as_ref()
                    .is_some_and(|v| !text[v.clone()].contains('{')),
                value: a.value.clone(),
            })
            .collect();
        out.push(ViewHelperUsage {
            form: UsageForm::Tag,
            prefix: prefix.to_string(),
            name: name.to_string(),
            range: t.name.clone(),
            name_range: t.name.start + prefix.len() + 1..t.name.end,
            arguments,
            span: t.span,
        });
    }
    let b = text.as_bytes();
    for e in expressions(text, false) {
        for (k, tk) in e.tokens.iter().enumerate() {
            if tk.kind != TokenKind::ViewHelper {
                continue;
            }
            let Some((prefix, name)) = split_name(&text[tk.range.clone()]) else {
                continue;
            };
            let mut arguments = Vec::new();
            let mut end = tk.range.end;
            if e.tokens
                .get(k + 1)
                .is_some_and(|x| x.kind == TokenKind::Paren && b[x.range.start] == b'(')
            {
                let (mut parens, mut braces) = (0i32, 0i32);
                for x in &e.tokens[k + 1..] {
                    match x.kind {
                        TokenKind::Paren if b[x.range.start] == b'(' => parens += 1,
                        TokenKind::Paren => {
                            parens -= 1;
                            if parens == 0 {
                                end = x.range.end;
                                break;
                            }
                        }
                        TokenKind::Brace if b[x.range.start] == b'{' => braces += 1,
                        TokenKind::Brace => braces -= 1,
                        TokenKind::ArgumentName if parens == 1 && braces == 0 => {
                            let (value, literal) = inline_value(text, x.range.end);
                            arguments.push(ArgumentRef {
                                name: text[x.range.clone()].to_string(),
                                name_range: x.range.clone(),
                                value,
                                literal,
                            });
                        }
                        _ => {}
                    }
                }
            }
            out.push(ViewHelperUsage {
                form: UsageForm::Inline,
                prefix: prefix.to_string(),
                name: name.to_string(),
                range: tk.range.clone(),
                name_range: tk.range.start + prefix.len() + 1..tk.range.end,
                arguments,
                span: tk.range.start..end,
            });
        }
    }
    out.sort_by_key(|u| u.range.start);
    out
}

/// Value of the inline argument whose name ends at `name_end`: `(range, literal)`.
fn inline_value(text: &str, name_end: usize) -> (Option<Range<usize>>, bool) {
    let b = text.as_bytes();
    let mut i = name_end;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    if b.get(i) != Some(&b':') {
        return (None, false);
    }
    i += 1;
    while i < b.len() && is_ws(b[i]) {
        i += 1;
    }
    let start = i;
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' => match string_end(b, i, b.len()) {
                Some(e) => i = e,
                None => break,
            },
            b'{' | b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b')' | b'}' | b']' | b',' if depth == 0 => break,
            b'}' | b']' | b')' => {
                depth -= 1;
                i += 1;
            }
            _ => i += 1,
        }
    }
    let mut end = i;
    while end > start && is_ws(b[end - 1]) {
        end -= 1;
    }
    if end <= start {
        return (None, false);
    }
    if matches!(b[start], b'\'' | b'"') && string_end(b, start, end) == Some(end) {
        let inner = start + 1..end - 1;
        let literal = !text[inner.clone()].contains('{');
        return (Some(inner), literal);
    }
    (Some(start..end), false)
}
