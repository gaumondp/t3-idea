use crate::Namespaces;
use crate::lex::{TokenKind, expressions};
use crate::tags::{ViewHelperUsage, find_viewhelpers};
use std::ops::Range;

/// Kind of a name reference.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefKind {
    /// Partial name (`partial=".."`).
    Partial,
    /// Section name (`section=".."`).
    Section,
    /// Layout name (`<f:layout name=".."/>`).
    Layout,
}

/// A name reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NameRef {
    /// What the name refers to.
    pub kind: RefKind,
    /// The name as written.
    pub name: String,
    /// Byte range of the name (without quotes).
    pub range: Range<usize>,
}

/// Literal string value of argument `arg` of a Fluid ViewHelper usage.
fn literal(u: &ViewHelperUsage, arg: &str) -> Option<Range<usize>> {
    let a = u.argument(arg)?;
    a.value.clone().filter(|_| a.literal)
}

fn text_of(text: &str, r: &Range<usize>) -> String {
    text.get(r.clone()).unwrap_or_default().to_string()
}

fn named(text: &str, u: &ViewHelperUsage, arg: &str, kind: RefKind, out: &mut Vec<NameRef>) {
    if let Some(range) = literal(u, arg) {
        let name = text_of(text, &range);
        if !name.is_empty() {
            out.push(NameRef { kind, name, range });
        }
    }
}

/// Find references to partials, sections and layouts.
///
/// Covers `<f:render partial=".." section="..">`, `<f:layout name="..">` and the
/// inline forms `{f:render(partial: '..', section: '..')}` and `{f:layout(name: '..')}`.
/// Only plain names count: a value with `{...}` or a variable is skipped. A prefix
/// counts when `ns` maps it to the Fluid standalone ViewHelpers.
pub fn find_references(text: &str, ns: &Namespaces) -> Vec<NameRef> {
    let mut out = Vec::new();
    for u in find_viewhelpers(text)
        .iter()
        .filter(|u| ns.is_fluid(&u.prefix))
    {
        match u.name.as_str() {
            "render" => {
                named(text, u, "partial", RefKind::Partial, &mut out);
                named(text, u, "section", RefKind::Section, &mut out);
            }
            "layout" => named(text, u, "name", RefKind::Layout, &mut out),
            _ => {}
        }
    }
    out
}

/// Find the sections defined by `<f:section name="..">` (for section completion).
///
/// Output: one [`NameRef`] of kind [`RefKind::Section`] per definition with a plain name.
pub fn find_sections(text: &str, ns: &Namespaces) -> Vec<NameRef> {
    let mut out = Vec::new();
    for u in find_viewhelpers(text)
        .iter()
        .filter(|u| ns.is_fluid(&u.prefix) && u.name == "section")
    {
        named(text, u, "name", RefKind::Section, &mut out);
    }
    out
}

/// Keys of the array literal `{a: 1, b: {c: 2}}` found in `text[range]` (top level only).
fn map_keys(text: &str, range: &Range<usize>) -> Vec<String> {
    let Some(sub) = text.get(range.clone()) else {
        return Vec::new();
    };
    let Some(e) = expressions(sub, false).into_iter().next() else {
        return Vec::new();
    };
    let mut depth = 0;
    let mut keys = Vec::new();
    for t in &e.tokens {
        match t.kind {
            TokenKind::Brace if sub.as_bytes()[t.range.start] == b'{' => depth += 1,
            TokenKind::Brace => depth -= 1,
            TokenKind::ArgumentName if depth == 1 => keys.push(sub[t.range.clone()].to_string()),
            _ => {}
        }
    }
    keys
}

/// Names of the variables declared before `offset`, in source order, without duplicates.
///
/// Sources: `f:for` (`as`, `iteration`, `key`), `f:variable` (`name`), `f:alias`
/// (keys of `map`), `f:render` (keys of `arguments`) and `<x:param name="..">`
/// component parameters. A declaration counts when its value ends at or before
/// `offset`. Scope is not tracked (a variable stays declared after its `f:for` ends).
/// shortcut: no scope tracking, add it when completion shows too many names.
pub fn variables_at(text: &str, offset: usize, ns: &Namespaces) -> Vec<String> {
    let mut out: Vec<String> = Vec::new();
    for u in find_viewhelpers(text) {
        let fluid = ns.is_fluid(&u.prefix);
        for a in &u.arguments {
            let Some(v) = a.value.clone().filter(|v| v.end <= offset) else {
                continue;
            };
            let names: Vec<String> = match (u.name.as_str(), a.name.as_str()) {
                ("for", "as" | "iteration" | "key") | ("variable", "name") | ("param", "name")
                    if a.literal && (fluid || u.name == "param") =>
                {
                    vec![text_of(text, &v)]
                }
                ("alias", "map") | ("render", "arguments") if fluid => map_keys(text, &v),
                _ => continue,
            };
            for n in names {
                if !n.is_empty() && !out.contains(&n) {
                    out.push(n);
                }
            }
        }
    }
    out
}
