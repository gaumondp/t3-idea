use crate::Namespaces;
use crate::lex::{expressions, find, string_end};
use crate::tags::scan_tags;
use std::ops::Range;

/// A text replacement: replace `range` of the source with `new_text`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    /// Byte range to replace.
    pub range: Range<usize>,
    /// Replacement text.
    pub new_text: String,
}

fn is_ws(c: u8) -> bool {
    matches!(c, b' ' | b'\t' | b'\r' | b'\n')
}

/// Split `s` at every `sep` outside strings and brackets. `None` if the string
/// literals or brackets are unbalanced.
fn split_top<'a>(s: &'a str, sep: &[u8]) -> Option<Vec<&'a str>> {
    let b = s.as_bytes();
    let (mut parts, mut depth, mut from, mut i) = (Vec::new(), 0usize, 0, 0);
    while i < b.len() {
        match b[i] {
            b'\'' | b'"' => i = string_end(b, i, b.len())?,
            b'{' | b'(' | b'[' => {
                depth += 1;
                i += 1;
            }
            b'}' | b')' | b']' => {
                depth = depth.checked_sub(1)?;
                i += 1;
            }
            _ if depth == 0 && b[i..].starts_with(sep) => {
                parts.push(&s[from..i]);
                i += sep.len();
                from = i;
            }
            _ => i += 1,
        }
    }
    (depth == 0).then(|| {
        parts.push(&s[from..]);
        parts
    })
}

/// A parsed inline call `prefix:name(arg: value, ...)`.
struct Call<'a> {
    full: &'a str,
    args: Vec<(&'a str, &'a str)>,
}

fn is_ident(s: &str) -> bool {
    s.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

fn parse_call(s: &str) -> Option<Call<'_>> {
    let s = s.trim();
    let open = s.find('(')?;
    let full = &s[..open];
    let (prefix, name) = full.split_once(':')?;
    if !is_ident(prefix)
        || !name.starts_with(|c: char| c.is_ascii_alphabetic())
        || !name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.')
    {
        return None;
    }
    let inner = s[open + 1..].strip_suffix(')')?;
    let mut args = Vec::new();
    let pieces = split_top(inner, b",")?;
    for (k, piece) in pieces.iter().enumerate() {
        let piece = piece.trim();
        if piece.is_empty() {
            if pieces.len() == 1 || k + 1 == pieces.len() {
                continue;
            }
            return None;
        }
        let (n, v) = piece.split_once(':')?;
        let (n, v) = (n.trim(), v.trim());
        if !is_ident(n) || v.is_empty() {
            return None;
        }
        args.push((n, v));
    }
    Some(Call { full, args })
}

/// Content of a quoted string literal that spans all of `s`.
fn unquote(s: &str) -> Option<String> {
    let b = s.as_bytes();
    (matches!(b.first(), Some(b'\'' | b'"')) && string_end(b, 0, b.len()) == Some(b.len()))
        .then(|| s[1..s.len() - 1].replace("\\'", "'").replace("\\\"", "\""))
}

// An attribute value is parsed exactly like a quoted inline string (Fluid 5
// `TemplateParser::recursiveArrayHandler` and `buildArgumentObjectTree`). An inline number
// becomes an int or a float and `true`, `false`, `null` become variable reads, so those keep
// their meaning in an attribute only in the cases below.

/// An integer without a leading zero: `10` and `"10"` give the same value to an `int` and a
/// `string` argument.
// shortcut: a `mixed` argument gets `"10"` instead of `10`; refuse integers too if a
// ViewHelper compares a `mixed` argument strictly.
fn is_plain_integer(s: &str) -> bool {
    !s.is_empty() && s.bytes().all(|c| c.is_ascii_digit()) && (s == "0" || !s.starts_with('0'))
}

/// Inline argument value to a double-quoted attribute value; `None` if no attribute value has
/// the same meaning (`true`, `false`, `null`, decimals, leading zeros, a `"`).
fn to_attribute(raw: &str) -> Option<String> {
    let v = match unquote(raw) {
        Some(text) => text,
        None if is_plain_integer(raw) || (raw.starts_with('{') && raw.ends_with('}')) => {
            raw.to_string()
        }
        None if matches!(raw, "true" | "false" | "null")
            || raw.starts_with(|c: char| c.is_ascii_digit() || c == '.' || c == '-') =>
        {
            return None;
        }
        None => format!("{{{raw}}}"),
    };
    (!v.contains('"')).then_some(v)
}

/// Attribute value to an inline argument value: a single-quoted string, unless the value is
/// exactly one variable or an array.
fn to_argument(v: &str) -> String {
    if let Some(inner) = v.strip_prefix('{').and_then(|x| x.strip_suffix('}')) {
        let inner = inner.trim();
        if is_ident(inner.split('.').next().unwrap_or_default())
            && inner
                .split('.')
                .all(|p| !p.is_empty() && p.chars().all(|c| c.is_ascii_alphanumeric() || c == '_'))
        {
            return inner.to_string();
        }
        if split_top(inner, b":").is_some_and(|p| p.len() > 1) {
            return v.to_string();
        }
    }
    format!("'{}'", v.replace('\'', "\\'"))
}

/// Convert the inline ViewHelper call around `offset` to tag syntax.
///
/// Handles `{x:name(a: 'v', b: var)}` and `{lhs -> x:name(...)}` (the left side
/// becomes the tag content). Refuses (`None`) when `offset` is not inside a
/// `{...}` expression, the expression is not one single call, it sits inside an
/// HTML tag (an attribute), or a value cannot be written in a double-quoted attribute.
pub fn inline_to_tag(text: &str, offset: usize) -> Option<TextEdit> {
    let e = expressions(text, false)
        .into_iter()
        .find(|e| e.range.start <= offset && offset <= e.range.end)?;
    if scan_tags(text)
        .iter()
        .any(|t| t.span.start < e.range.start && e.range.start < t.span.end)
    {
        return None;
    }
    let inner = text.get(e.range.start + 1..e.range.end - 1)?.trim();
    let parts = split_top(inner, b"->")?;
    let (lhs, call) = match parts.as_slice() {
        [call] => (None, *call),
        [lhs, call] if !lhs.trim().is_empty() && parse_call(lhs).is_none() => {
            (Some(lhs.trim()), *call)
        }
        _ => return None,
    };
    let call = parse_call(call)?;
    let mut tag = format!("<{}", call.full);
    for (n, v) in &call.args {
        tag.push_str(&format!(" {n}=\"{}\"", to_attribute(v)?));
    }
    match lhs {
        None => tag.push_str(" />"),
        Some(l) => {
            let content = match unquote(l) {
                Some(t) => t,
                None if l.starts_with('{') && l.ends_with('}') => l.to_string(),
                None => format!("{{{l}}}"),
            };
            tag.push_str(&format!(">{content}</{}>", call.full));
        }
    }
    Some(TextEdit {
        range: e.range,
        new_text: tag,
    })
}

/// Convert the ViewHelper tag around `offset` to inline syntax.
///
/// Handles `<x:name a="v" />`, `<x:name></x:name>` and `<x:name a="v">{expr}</x:name>`
/// (the content becomes the left side of `->`). Refuses (`None`) when `offset` is
/// not in an opening tag of a prefixed tag, an attribute has no value, or the
/// content is anything but one `{...}` expression.
pub fn tag_to_inline(text: &str, offset: usize) -> Option<TextEdit> {
    let t = scan_tags(text)
        .into_iter()
        .find(|t| t.span.start <= offset && offset < t.span.end)?;
    let full = &text[t.name.clone()];
    let (prefix, name) = full.split_once(':')?;
    if prefix.is_empty() || !name.starts_with(|c: char| c.is_ascii_alphabetic()) {
        return None;
    }
    let mut args = Vec::new();
    for a in &t.attrs {
        let v = &text[a.value.clone()?];
        args.push(format!("{}: {}", &text[a.name.clone()], to_argument(v)));
    }
    let args = args.join(", ");
    let (end, lhs) = if t.self_closing {
        (t.span.end, None)
    } else {
        let close = format!("</{full}");
        let at = find(text.as_bytes(), t.span.end, close.as_bytes())?;
        let after = at + close.len();
        let gt = text.as_bytes()[after..].iter().position(|&c| !is_ws(c))? + after;
        if text.as_bytes()[gt] != b'>' {
            return None;
        }
        let between = text[t.span.end..at].trim();
        if between.is_empty() {
            (gt + 1, None)
        } else {
            let e = expressions(between, false).into_iter().next()?;
            if e.range != (0..between.len()) {
                return None;
            }
            (gt + 1, Some(between[1..between.len() - 1].trim()))
        }
    };
    let call = format!("{full}({args})");
    let new_text = match lhs {
        Some(l) if !l.is_empty() => format!("{{{l} -> {call}}}"),
        _ => format!("{{{call}}}"),
    };
    Some(TextEdit {
        range: t.span.start..end,
        new_text,
    })
}

/// Convert the HTML comment around `offset` to `<f:comment>`.
///
/// The Fluid prefix is `f` when `ns` maps it to the Fluid ViewHelpers, else the
/// first prefix that does. Conditional comments (`<!--[if ..]>`) are refused.
pub fn comment_to_fluid(text: &str, offset: usize, ns: &Namespaces) -> Option<TextEdit> {
    let b = text.as_bytes();
    let head = b.get(..offset.min(b.len()))?;
    let start = head.windows(4).rposition(|w| w == b"<!--")?;
    let end = find(b, start + 4, b"-->")? + 3;
    if offset > end || end < start + 7 {
        return None;
    }
    let inner = &text[start + 4..end - 3];
    // A `</x:comment>` inside would close the new comment early.
    if inner.trim_start().starts_with("[if")
        || inner.contains("<![endif]")
        || inner.contains(":comment>")
    {
        return None;
    }
    let prefix = if ns.is_fluid("f") {
        "f"
    } else {
        ns.prefix_of(crate::namespaces::FLUID_VH).unwrap_or("f")
    };
    Some(TextEdit {
        range: start..end,
        new_text: format!("<{prefix}:comment>{inner}</{prefix}:comment>"),
    })
}
