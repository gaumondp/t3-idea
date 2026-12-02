//! FL-2 ViewHelper argument completion and hover, FL-11 Fluid 5 diagnostics.
//!
//! Arguments of a project ViewHelper come from the `registerArgument('name', 'type',
//! 'description', required)` calls of its class file (text scan), plus those of the parent class
//! named in `extends` when that class is in the project (one level). Core `f:` ViewHelpers use a
//! small hand-written table.
//!
//! `shortcut:` the core table covers 12 ViewHelpers and their main arguments only, written from
//! memory of the Fluid documentation: verify it against the Fluid version in use and extend when
//! a real template needs more. Arguments inherited from `AbstractTagBasedViewHelper` (`class`,
//! `id`, ...) are not listed. Argument completion does not hide arguments already present.

use std::ops::Range as Bytes;

use openidea_plugin::diagnostics::Document;
use openidea_plugin::hover::Hover;
use openidea_plugin::providers::{CompletionItem, CompletionKind};
use openidea_plugin::{Diagnostic, Position, Range, Severity, text};
use t3idea_fluid::{UsageForm, ViewHelperUsage, find_viewhelpers};

use crate::fluid::{Ctx, is_fluid, is_ident, quoted};

/// One ViewHelper argument.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Arg {
    pub name: String,
    pub ty: String,
    pub required: bool,
    pub desc: String,
}

/// What a ViewHelper class file says about itself.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub(crate) struct VhDoc {
    /// First paragraph of the class docblock.
    pub summary: String,
    /// Arguments registered in this file.
    pub args: Vec<Arg>,
    /// Fully qualified name of the `extends` class.
    pub parent: Option<String>,
}

/// Reads `registerArgument` calls, the class docblock summary and the parent class of `src`.
pub(crate) fn parse_viewhelper_php(src: &str) -> VhDoc {
    let mut args = Vec::new();
    for (at, _) in src.match_indices("registerArgument(") {
        if src[..at].trim_end().ends_with("function") {
            continue;
        }
        let parts = split_args(&src[at + "registerArgument(".len()..]);
        let Some((name, _)) = parts.first().and_then(|p| quoted(p.trim())) else {
            continue;
        };
        let text_of = |i: usize| {
            parts.get(i).map(|p| {
                let p = p.trim();
                quoted(p).map(|(v, _)| v).unwrap_or_else(|| {
                    p.trim_start_matches('\\')
                        .trim_end_matches("::class")
                        .to_string()
                })
            })
        };
        args.push(Arg {
            name,
            ty: text_of(1).unwrap_or_default(),
            desc: parts
                .get(2)
                .and_then(|p| quoted(p.trim()).map(|(v, _)| v))
                .unwrap_or_default(),
            required: parts
                .get(3)
                .is_some_and(|p| p.trim().eq_ignore_ascii_case("true")),
        });
    }
    let (summary, parent) = class_facts(src);
    VhDoc {
        summary,
        args,
        parent,
    }
}

/// Top-level comma separated parts of a call whose `(` was just consumed, up to its `)`.
fn split_args(s: &str) -> Vec<&str> {
    let (mut out, mut depth, mut from) = (Vec::new(), 0usize, 0);
    let mut chars = s.char_indices();
    while let Some((i, c)) = chars.next() {
        match c {
            '\'' | '"' => {
                while let Some((_, d)) = chars.next() {
                    if d == '\\' {
                        chars.next();
                    } else if d == c {
                        break;
                    }
                }
            }
            '(' | '[' => depth += 1,
            ')' | ']' if depth > 0 => depth -= 1,
            ')' => {
                out.push(&s[from..i]);
                return out;
            }
            ',' if depth == 0 => {
                out.push(&s[from..i]);
                from = i + 1;
            }
            _ => {}
        }
    }
    out
}

/// Docblock summary and fully qualified parent of the first class declaration of `src`.
fn class_facts(src: &str) -> (String, Option<String>) {
    let mut namespace = String::new();
    let mut uses: Vec<(String, String)> = Vec::new();
    let mut offset = 0;
    for line in src.split_inclusive('\n') {
        let t = line.trim();
        if let Some(n) = t.strip_prefix("namespace ") {
            namespace = n.trim_end_matches(';').trim().to_string();
        } else if let Some(u) = t.strip_prefix("use ").and_then(|u| u.strip_suffix(';')) {
            let (path, alias) = u.split_once(" as ").unwrap_or((u, ""));
            let path = path.trim().trim_start_matches('\\');
            let alias = if alias.is_empty() {
                path.rsplit('\\').next().unwrap_or(path)
            } else {
                alias.trim()
            };
            uses.push((alias.to_string(), path.to_string()));
        } else if let Some(decl) = ["final ", "abstract ", "readonly "]
            .iter()
            .fold(t, |t, m| t.strip_prefix(m).unwrap_or(t))
            .strip_prefix("class ")
        {
            let parent = decl
                .split_once(" extends ")
                .and_then(|(_, r)| r.split(|c: char| c.is_whitespace() || c == '{').next())
                .filter(|n| !n.is_empty())
                .map(|n| qualify(n, &namespace, &uses));
            return (docblock_summary(&src[..offset]), parent);
        }
        offset += line.len();
    }
    (String::new(), None)
}

fn qualify(name: &str, namespace: &str, uses: &[(String, String)]) -> String {
    if let Some(abs) = name.strip_prefix('\\') {
        return abs.to_string();
    }
    let (first, rest) = name.split_once('\\').unwrap_or((name, ""));
    if let Some((_, path)) = uses.iter().find(|(alias, _)| alias == first) {
        return if rest.is_empty() {
            path.clone()
        } else {
            format!("{path}\\{rest}")
        };
    }
    if namespace.is_empty() {
        name.to_string()
    } else {
        format!("{namespace}\\{name}")
    }
}

/// First paragraph of the docblock that ends `before` (attribute lines in between are skipped).
fn docblock_summary(before: &str) -> String {
    let mut rest = before.trim_end();
    while let Some(i) = rest.rfind('\n') {
        if !rest[i + 1..].trim_start().starts_with("#[") {
            break;
        }
        rest = rest[..i].trim_end();
    }
    let Some(body) = rest.strip_suffix("*/") else {
        return String::new();
    };
    let Some(open) = body.rfind("/**") else {
        return String::new();
    };
    let mut out: Vec<&str> = Vec::new();
    for line in body[open + 3..].lines() {
        let l = line.trim().trim_start_matches('*').trim();
        if l.starts_with('@') || (l.is_empty() && !out.is_empty()) {
            break;
        }
        if !l.is_empty() {
            out.push(l);
        }
    }
    out.join(" ")
}

/// Where an argument name is being typed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct ArgSite {
    pub prefix: String,
    pub name: String,
    /// Byte offset where the typed part of the argument name starts.
    pub start: usize,
}

fn is_name(c: char) -> bool {
    is_ident(c) || c == '.'
}

/// The ViewHelper call whose argument name is being typed at `offset`: after `<ns:name ` or
/// inside `{ns:name(`, outside quotes, at the start of an argument.
// shortcut: a `>` inside an attribute value that is not quoted ends the tag early.
pub(crate) fn arg_site(text: &str, offset: usize) -> Option<ArgSite> {
    let before = text.get(..offset)?;
    tag_site(before).or_else(|| inline_site(before))
}

fn split_call(full: &str) -> Option<(String, String)> {
    let (prefix, name) = full.split_once(':')?;
    (!prefix.is_empty()
        && prefix.chars().all(is_ident)
        && !name.is_empty()
        && name.chars().all(is_name))
    .then(|| (prefix.to_string(), name.to_string()))
}

/// Length of the identifier typed at the end of `s`.
fn typed_len(s: &str) -> usize {
    s.len() - s.trim_end_matches(|c: char| is_ident(c) || c == '-').len()
}

fn tag_site(before: &str) -> Option<ArgSite> {
    let lt = before.rfind('<')?;
    let seg = &before[lt + 1..];
    let name_end = seg.find(char::is_whitespace)?;
    let (prefix, name) = split_call(&seg[..name_end])?;
    let attrs = &seg[name_end..];
    let mut quote = None;
    for c in attrs.chars() {
        match (quote, c) {
            (None, '"' | '\'') => quote = Some(c),
            (Some(q), c) if c == q => quote = None,
            (None, '>') => return None,
            _ => {}
        }
    }
    let typed = typed_len(attrs);
    let lead = &attrs[..attrs.len() - typed];
    (quote.is_none() && lead.ends_with(char::is_whitespace)).then_some(ArgSite {
        prefix,
        name,
        start: before.len() - typed,
    })
}

fn inline_site(before: &str) -> Option<ArgSite> {
    let floor = before.ceil_char_boundary(before.len().saturating_sub(4000));
    before[floor..]
        .match_indices('{')
        .find_map(|(i, _)| inline_from(before, floor + i))
}

/// Scans `before[from..]` (starting at a `{`) and reports the call whose argument list is open at its end.
fn inline_from(before: &str, from: usize) -> Option<ArgSite> {
    // Open brackets: the ViewHelper call of a `(` (if any) and the offset after its last separator.
    let mut stack: Vec<(Option<(String, String)>, usize)> = Vec::new();
    let mut quote: Option<char> = None;
    let mut chars = before[from..].char_indices();
    while let Some((i, c)) = chars.next() {
        let at = from + i;
        if let Some(q) = quote {
            if c == '\\' {
                chars.next();
            } else if c == q {
                quote = None;
            }
            continue;
        }
        match c {
            '"' | '\'' => quote = Some(c),
            '{' | '[' => stack.push((None, at + 1)),
            '(' => {
                let tok = &before[..at];
                let start = tok.trim_end_matches(|c: char| is_name(c) || c == ':').len();
                let call = split_call(&tok[start..]).filter(|_| {
                    !tok[..start]
                        .chars()
                        .next_back()
                        .is_some_and(|p| is_ident(p) || p == ':')
                });
                stack.push((call, at + 1));
            }
            '}' | ']' | ')' => {
                stack.pop()?;
            }
            ',' => {
                if let Some(top) = stack.last_mut() {
                    top.1 = at + 1;
                }
            }
            _ => {}
        }
    }
    if quote.is_some() {
        return None;
    }
    let (call, sep) = stack.pop()?;
    let (prefix, name) = call?;
    let seg = &before[sep..];
    let typed = typed_len(seg);
    seg[..seg.len() - typed]
        .trim()
        .is_empty()
        .then_some(ArgSite {
            prefix,
            name,
            start: before.len() - typed,
        })
}

/// Static table entry: name, type, required, description.
type CoreArg = (&'static str, &'static str, bool, &'static str);

/// Arguments shared by `f:link.page` and `f:uri.page`.
const PAGE_ARGS: &[CoreArg] = &[
    (
        "pageUid",
        "integer",
        false,
        "Target page; the current page when empty.",
    ),
    (
        "additionalParams",
        "array",
        false,
        "Extra query parameters.",
    ),
    ("pageType", "integer", false, "Page type (type parameter)."),
    ("noCache", "boolean", false, "Add no_cache to the target."),
    ("section", "string", false, "Anchor, without the hash sign."),
    ("absolute", "boolean", false, "Create an absolute URL."),
    (
        "addQueryString",
        "string",
        false,
        "Keep the current query string.",
    ),
    ("language", "string", false, "Target language."),
];

/// Core ViewHelper: name, summary, arguments.
const CORE_DOCS: &[(&str, &str, &[CoreArg])] = &[
    (
        "if",
        "Renders its content when the condition is true; f:then and f:else give the branches.",
        &[
            (
                "condition",
                "boolean",
                false,
                "Boolean expression that decides the branch.",
            ),
            (
                "then",
                "mixed",
                false,
                "Value returned when the condition is true.",
            ),
            (
                "else",
                "mixed",
                false,
                "Value returned when the condition is false.",
            ),
        ],
    ),
    (
        "for",
        "Repeats its content once per item of a list.",
        &[
            (
                "each",
                "array",
                true,
                "The list (array or iterable) to loop over.",
            ),
            (
                "as",
                "string",
                true,
                "Variable name that holds the current item.",
            ),
            (
                "key",
                "string",
                false,
                "Variable name that holds the current key.",
            ),
            ("reverse", "boolean", false, "Walk the list from the end."),
            (
                "iteration",
                "string",
                false,
                "Variable name for the loop info (index, cycle, isFirst, isLast).",
            ),
        ],
    ),
    (
        "variable",
        "Sets a template variable for the rest of the current scope.",
        &[
            (
                "value",
                "mixed",
                false,
                "Value to store; the tag content is used when empty.",
            ),
            ("name", "string", true, "Name of the variable."),
        ],
    ),
    (
        "render",
        "Renders a section, a partial, or a delegate.",
        &[
            (
                "section",
                "string",
                false,
                "Section of this template or of the partial to render.",
            ),
            (
                "partial",
                "string",
                false,
                "Partial to render, without extension.",
            ),
            (
                "delegate",
                "string",
                false,
                "Class rendered instead of a section or partial.",
            ),
            (
                "arguments",
                "array",
                false,
                "Variables passed to the section or partial.",
            ),
            (
                "optional",
                "boolean",
                false,
                "Render nothing instead of failing when the target is missing.",
            ),
            (
                "default",
                "mixed",
                false,
                "Value used when an optional target is missing.",
            ),
            (
                "contentAs",
                "string",
                false,
                "Variable that receives the tag content inside the partial.",
            ),
        ],
    ),
    (
        "translate",
        "Looks up a label by key in a language file and returns the text for the current language.",
        &[
            (
                "key",
                "string",
                false,
                "Label key, or a full LLL:EXT: reference.",
            ),
            ("id", "string", false, "Alias of key."),
            (
                "default",
                "string",
                false,
                "Text used when no translation exists.",
            ),
            (
                "arguments",
                "array",
                false,
                "Values for the placeholders of the label.",
            ),
            (
                "extensionName",
                "string",
                false,
                "Extension whose language file is used.",
            ),
            (
                "languageKey",
                "string",
                false,
                "Language to use instead of the current one.",
            ),
            (
                "alternativeLanguageKeys",
                "array",
                false,
                "Fallback languages.",
            ),
        ],
    ),
    (
        "section",
        "Marks a part of the template that f:render can output by name.",
        &[("name", "string", true, "Name of the section.")],
    ),
    (
        "layout",
        "Selects the layout file that wraps this template.",
        &[("name", "string", false, "Layout name, without extension.")],
    ),
    (
        "comment",
        "Drops its content; nothing inside is rendered or evaluated.",
        &[],
    ),
    (
        "format.html",
        "Parses links and tags written as HTML in the content, like lib.parseFunc_RTE.",
        &[(
            "parseFuncTSPath",
            "string",
            false,
            "TypoScript path of the parseFunc setup.",
        )],
    ),
    (
        "format.raw",
        "Outputs the value without HTML escaping.",
        &[(
            "value",
            "mixed",
            false,
            "Value to output; the tag content is used when empty.",
        )],
    ),
    (
        "link.page",
        "Renders an a tag that links to a page.",
        PAGE_ARGS,
    ),
    (
        "uri.page",
        "Returns the URL of a page, without an a tag.",
        PAGE_ARGS,
    ),
];

/// Table entry of a core `f:` ViewHelper.
pub(crate) fn core_doc(name: &str) -> Option<VhDoc> {
    let (_, summary, args) = CORE_DOCS.iter().find(|(n, _, _)| *n == name)?;
    Some(VhDoc {
        summary: (*summary).to_string(),
        args: args
            .iter()
            .map(|(n, t, r, d)| Arg {
                name: (*n).to_string(),
                ty: (*t).to_string(),
                required: *r,
                desc: (*d).to_string(),
            })
            .collect(),
        parent: None,
    })
}

/// One finding of the Fluid 5 checks.
#[derive(Debug, Clone, PartialEq, Eq)]
pub(crate) struct Issue {
    pub range: Bytes<usize>,
    pub code: &'static str,
    pub message: String,
}

/// Arguments that name a variable the ViewHelper defines.
const DEFINING: &[(&str, &[&str])] = &[
    ("variable", &["name"]),
    ("for", &["as", "key", "iteration"]),
];

const UNDERSCORE: &str = "T3-FLD-FLUID5-UNDERSCORE";

fn underscore_issue(range: Bytes<usize>, name: &str) -> Issue {
    Issue {
        range,
        code: UNDERSCORE,
        message: format!(
            "Variable names starting with an underscore are reserved in Fluid 5: {name}"
        ),
    }
}

/// Fluid 5 problems of `src`: underscore variable names, `{_x}` usage, literal values of the
/// wrong type for core ViewHelper arguments. `is_core` tells which prefixes are core `f:`.
pub(crate) fn fluid5_issues(
    src: &str,
    usages: &[ViewHelperUsage],
    is_core: impl Fn(&str) -> bool,
) -> Vec<Issue> {
    let mut out = Vec::new();
    for u in usages.iter().filter(|u| is_core(&u.prefix)) {
        let defining = DEFINING
            .iter()
            .find(|(n, _)| *n == u.name)
            .map_or(&[][..], |(_, a)| *a);
        let table = core_doc(&u.name);
        for a in u.arguments.iter().filter(|a| a.literal) {
            let Some(range) = a.value.clone().filter(|r| !r.is_empty()) else {
                continue;
            };
            let value = &src[range.clone()];
            if defining.contains(&a.name.as_str()) {
                if value.starts_with('_') {
                    out.push(underscore_issue(range, value));
                }
                continue;
            }
            let Some(arg) = table
                .as_ref()
                .and_then(|t| t.args.iter().find(|x| x.name == a.name))
            else {
                continue;
            };
            let word = value.chars().all(|c| c.is_ascii_alphabetic());
            let wrong = match arg.ty.as_str() {
                "array" => true,
                "boolean" => word && !matches!(value.to_lowercase().as_str(), "true" | "false"),
                "integer" => !value
                    .trim_start_matches('-')
                    .chars()
                    .all(|c| c.is_ascii_digit()),
                _ => false,
            };
            if wrong {
                out.push(Issue {
                    range,
                    code: "T3-FLD-FLUID5-ARG-TYPE",
                    message: format!(
                        "f:{} argument {} expects {}, got the text \"{value}\"",
                        u.name, a.name, arg.ty
                    ),
                });
            }
        }
    }
    // `{_x}` usage, except `{_all}`.
    for (at, _) in src.match_indices("{_") {
        let id = &src[at + 1..];
        let len = id.find(|c: char| !is_ident(c)).unwrap_or(id.len());
        if len > 1 && &id[..len] != "_all" && !src[..at].ends_with('{') {
            out.push(underscore_issue(at + 1..at + 1 + len, &id[..len]));
        }
    }
    out.sort_by_key(|i| i.range.start);
    out
}

fn item(arg: &Arg, replace: Range) -> CompletionItem {
    let mut i = CompletionItem::new(&arg.name, CompletionKind::Property);
    i.detail = Some(format!(
        "{}{}{}{}",
        arg.ty,
        if arg.required { ", required" } else { "" },
        if arg.desc.is_empty() { "" } else { ": " },
        arg.desc
    ));
    i.replace = Some(replace);
    i.sort_text = Some(format!("{}{}", u8::from(!arg.required), arg.name));
    i
}

/// Documentation of the ViewHelper `prefix:name`, from the table or the class files.
fn doc_of(ctx: &Ctx, src: &str, prefix: &str, name: &str) -> Option<VhDoc> {
    let ns = ctx.namespaces(src);
    if is_fluid(&ns, prefix)
        && let Some(d) = core_doc(name)
    {
        return Some(d);
    }
    let usage = ViewHelperUsage {
        form: UsageForm::Tag,
        prefix: prefix.to_string(),
        name: name.to_string(),
        range: 0..0,
        name_range: 0..0,
        arguments: Vec::new(),
        span: 0..0,
    };
    let file = ctx.class_files(&usage, &ns).into_iter().next()?;
    let mut doc = parse_viewhelper_php(&ctx.project.read_file(&file).ok()?);
    if let Some(parent) = doc.parent.clone()
        && let Some(pf) = ctx
            .index
            .class_files(&parent)
            .into_iter()
            .find(|f| crate::index::contains(&ctx.project, f))
        && let Ok(src) = ctx.project.read_file(&pf)
    {
        for a in parse_viewhelper_php(&src).args {
            if !doc.args.iter().any(|x| x.name == a.name) {
                doc.args.push(a);
            }
        }
    }
    Some(doc)
}

/// Argument completion after `<ns:name ` and inside `{ns:name(`.
pub fn completion(doc: &Document, at: Position) -> Vec<CompletionItem> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(site) = arg_site(&doc.text, offset) else {
        return Vec::new();
    };
    let Some(ctx) = Ctx::of(doc) else {
        return Vec::new();
    };
    let Some(d) = doc_of(&ctx, &doc.text, &site.prefix, &site.name) else {
        return Vec::new();
    };
    let typed = doc.text[site.start..offset].to_lowercase();
    let replace = Range::new(text::position(&doc.text, site.start), at);
    d.args
        .iter()
        .filter(|a| a.name.to_lowercase().starts_with(&typed))
        .map(|a| item(a, replace))
        .collect()
}

fn table(d: &VhDoc) -> String {
    let mut md = String::new();
    if !d.summary.is_empty() {
        md.push_str(&d.summary);
        md.push_str("\n\n");
    }
    if d.args.is_empty() {
        md.push_str("No arguments.");
        return md;
    }
    md.push_str("| Argument | Type | Required | Description |\n|---|---|---|---|\n");
    for a in &d.args {
        let cell = |s: &str| s.replace('|', "\\|").replace('\n', " ");
        md.push_str(&format!(
            "| {} | {} | {} | {} |\n",
            cell(&a.name),
            cell(&a.ty),
            if a.required { "yes" } else { "no" },
            cell(&a.desc)
        ));
    }
    md
}

/// Hover on a ViewHelper name or argument name: docblock summary and argument table.
pub fn hover(doc: &Document, at: Position) -> Option<Hover> {
    let offset = text::offset(&doc.text, at)?;
    let ctx = Ctx::of(doc)?;
    let usage = find_viewhelpers(&doc.text)
        .into_iter()
        .find(|u| u.span.start <= offset && offset <= u.span.end)?;
    let arg = usage
        .arguments
        .iter()
        .find(|a| a.name_range.start <= offset && offset <= a.name_range.end);
    let on_name = usage.range.start <= offset && offset <= usage.range.end;
    if !on_name && arg.is_none() {
        return None;
    }
    let d = doc_of(&ctx, &doc.text, &usage.prefix, &usage.name)?;
    let (md, range) = match arg {
        Some(a) => {
            let line = d.args.iter().find(|x| x.name == a.name).map_or_else(
                || format!("**{}**\n\n", a.name),
                |x| {
                    format!(
                        "**{}** ({}{}){}\n\n",
                        x.name,
                        x.ty,
                        if x.required { ", required" } else { "" },
                        if x.desc.is_empty() {
                            String::new()
                        } else {
                            format!(": {}", x.desc)
                        }
                    )
                },
            );
            (format!("{line}{}", table(&d)), a.name_range.clone())
        }
        None => (
            format!("**{}:{}**\n\n{}", usage.prefix, usage.name, table(&d)),
            usage.range.clone(),
        ),
    };
    Some(Hover::new(md).range(Range::new(
        text::position(&doc.text, range.start),
        text::position(&doc.text, range.end),
    )))
}

/// FL-11: Fluid 5 warnings for templates of extensions that target TYPO3 14.
pub fn diagnostics(doc: &Document) -> Vec<Diagnostic> {
    if crate::services::target_major(&doc.path) != Some(14) {
        return Vec::new();
    }
    let Some(ctx) = Ctx::of(doc) else {
        return Vec::new();
    };
    let ns = ctx.namespaces(&doc.text);
    let usages = find_viewhelpers(&doc.text);
    fluid5_issues(&doc.text, &usages, |p| is_fluid(&ns, p))
        .into_iter()
        .map(|i| {
            Diagnostic::new(
                Range::new(
                    text::position(&doc.text, i.range.start),
                    text::position(&doc.text, i.range.end),
                ),
                Severity::Warning,
                i.message,
            )
            .code(i.code)
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    const BOX_PHP: &str = r#"<?php
declare(strict_types=1);

namespace Acme\MyExt\ViewHelpers;

use Acme\MyExt\Base\AbstractBaseViewHelper as Base;

/**
 * Renders a decorated box around its content.
 *
 * More text that is not part of the summary.
 *
 * @api
 */
#[Something]
final class BoxViewHelper extends Base
{
    public function initializeArguments(): void
    {
        parent::initializeArguments();
        $this->registerArgument('title', 'string', 'Heading of the box', true);
        $this->registerArgument("size", 'int', "How " . 'big', false, 3);
        $this->registerArgument('items', 'array', 'List, of (things)', false, []);
        $this->registerArgument($dynamic, 'string', 'skipped');
    }
}
"#;

    const BASE_PHP: &str = r#"<?php
namespace Acme\MyExt\Base;

abstract class AbstractBaseViewHelper extends \TYPO3Fluid\Fluid\Core\ViewHelper\AbstractViewHelper
{
    public function initializeArguments(): void
    {
        $this->registerArgument('theme', 'string', 'Colour theme');
    }
}
"#;

    #[test]
    fn fl2_registered_arguments_summary_and_parent_are_read() {
        let d = parse_viewhelper_php(BOX_PHP);
        assert_eq!(d.summary, "Renders a decorated box around its content.");
        assert_eq!(
            d.args,
            vec![
                Arg {
                    name: "title".into(),
                    ty: "string".into(),
                    required: true,
                    desc: "Heading of the box".into()
                },
                Arg {
                    name: "size".into(),
                    ty: "int".into(),
                    required: false,
                    desc: "How ".into()
                },
                Arg {
                    name: "items".into(),
                    ty: "array".into(),
                    required: false,
                    desc: "List, of (things)".into()
                },
            ]
        );
        assert_eq!(
            d.parent.as_deref(),
            Some("Acme\\MyExt\\Base\\AbstractBaseViewHelper")
        );
    }

    #[test]
    fn fl2_parent_names_resolve_from_namespace_and_fqcn() {
        let same = "<?php\nnamespace A\\B;\nclass X extends Y {}\n";
        assert_eq!(
            parse_viewhelper_php(same).parent.as_deref(),
            Some("A\\B\\Y")
        );
        let abs = "<?php\nnamespace A\\B;\nclass X extends \\C\\D implements E {}\n";
        assert_eq!(parse_viewhelper_php(abs).parent.as_deref(), Some("C\\D"));
        let none = "<?php\nclass X {}\n";
        assert_eq!(parse_viewhelper_php(none).parent, None);
        assert_eq!(parse_viewhelper_php("").args.len(), 0);
    }

    fn site(src: &str) -> Option<(String, String, String)> {
        let off = src.find('|').expect("marker");
        let t = src.replacen('|', "", 1);
        arg_site(&t, off).map(|s| (s.prefix, s.name, t[s.start..off].to_string()))
    }

    fn some(p: &str, n: &str, typed: &str) -> Option<(String, String, String)> {
        Some((p.into(), n.into(), typed.into()))
    }

    #[test]
    fn fl2_tag_argument_position() {
        assert_eq!(site("<f:for |"), some("f", "for", ""));
        assert_eq!(site("<f:for each=\"{a}\" a|"), some("f", "for", "a"));
        assert_eq!(
            site("<f:format.html\n  pa|\n>"),
            some("f", "format.html", "pa")
        );
        assert_eq!(site("x <my:box title='a b' |"), some("my", "box", ""));
    }

    #[test]
    fn fl2_tag_argument_position_rejects_other_places() {
        assert_eq!(site("<f:for|"), None, "still typing the name");
        assert_eq!(site("<f:for each=\"|"), None, "inside a value");
        assert_eq!(site("<f:for each=|"), None, "after the equals sign");
        assert_eq!(site("<f:for each=\"a\">|"), None, "tag closed");
        assert_eq!(site("<div |"), None, "not a ViewHelper");
        assert_eq!(
            site("<f:for each='{x}' as=\"it's\" |"),
            some("f", "for", "")
        );
    }

    #[test]
    fn fl2_inline_argument_position() {
        assert_eq!(site("{f:for(|"), some("f", "for", ""));
        assert_eq!(site("{f:for(each: items, a|"), some("f", "for", "a"));
        assert_eq!(site("{items -> f:for(|"), some("f", "for", ""));
        assert_eq!(
            site("<p>it's</p> {my:box(title: 'x, y', |"),
            some("my", "box", "")
        );
        assert_eq!(site("<f:if condition=\"{f:for(|"), some("f", "for", ""));
    }

    #[test]
    fn fl2_inline_argument_position_rejects_other_places() {
        assert_eq!(site("{f:for(each: |"), None, "value position");
        assert_eq!(site("{f:for(each: 'a|"), None, "in a quote");
        assert_eq!(site("{f:for(each: items)|"), None, "call closed");
        assert_eq!(site("{f:for(each: {a|"), None, "nested expression");
        assert_eq!(site("{foo(|"), None, "no prefix");
    }

    #[test]
    fn fl2_core_table_covers_the_twelve_viewhelpers() {
        for n in [
            "if",
            "for",
            "variable",
            "render",
            "translate",
            "section",
            "layout",
            "comment",
            "format.html",
            "format.raw",
            "link.page",
            "uri.page",
        ] {
            let d = core_doc(n).unwrap_or_else(|| panic!("{n}"));
            assert!(!d.summary.is_empty(), "{n}");
        }
        assert!(core_doc("nope").is_none());
        let f = core_doc("for").expect("for");
        let each = f.args.iter().find(|a| a.name == "each").expect("each");
        assert!(each.required);
        assert_eq!(each.ty, "array");
    }

    // ---- glue ------------------------------------------------------------------------------

    const PAGE: &str = "/p/packages/my_ext/Resources/Private/Templates/Page.html";
    const NS: &str = "{namespace my=Acme\\MyExt\\ViewHelpers}\n";

    fn project(major: &str) -> MockHost {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        let m = "/p/packages/my_ext";
        mock.add_file(
            &format!("{m}/composer.json"),
            &format!(
                r#"{{"name":"v/my_ext","type":"typo3-cms-extension","require":{{"typo3/cms-core":"^{major}.0"}},"extra":{{"typo3/cms":{{"extension-key":"my_ext"}}}},"autoload":{{"psr-4":{{"Acme\\MyExt\\":"Classes/"}}}}}}"#
            ),
        );
        mock.add_file(
            &format!("{m}/Classes/ViewHelpers/BoxViewHelper.php"),
            BOX_PHP,
        );
        mock.add_file(
            &format!("{m}/Classes/Base/AbstractBaseViewHelper.php"),
            BASE_PHP,
        );
        mock.add_file(PAGE, "x");
        mock
    }

    fn doc_at(path: &str, src: &str) -> (Document, Position) {
        let off = src.find('|').expect("marker");
        let t = src.replacen('|', "", 1);
        let pos = text::position(&t, off);
        (
            Document {
                path: path.into(),
                language: "html".into(),
                version: 1,
                text: t,
            },
            pos,
        )
    }

    fn labels(items: &[CompletionItem]) -> Vec<&str> {
        let mut v: Vec<&str> = items.iter().map(|i| i.label.as_str()).collect();
        v.sort();
        v
    }

    #[test]
    fn fl2_project_viewhelper_arguments_include_the_parent_class() {
        let _m = project("13");
        let (d, p) = doc_at(PAGE, &format!("{NS}<my:box |"));
        let items = completion(&d, p);
        assert_eq!(labels(&items), vec!["items", "size", "theme", "title"]);
        let title = items.iter().find(|i| i.label == "title").expect("title");
        assert!(
            title
                .detail
                .as_deref()
                .is_some_and(|x| x.contains("string") && x.contains("required"))
        );
        let (d, p) = doc_at(PAGE, &format!("{NS}{{my:box(title: 'a', th|"));
        assert_eq!(labels(&completion(&d, p)), vec!["theme"]);
        let typed = completion(&d, p);
        assert_eq!(
            typed[0]
                .replace
                .map(|r| (r.start.character, r.end.character)),
            Some((20, 22))
        );
    }

    #[test]
    fn fl2_core_viewhelper_arguments_come_from_the_table() {
        let _m = project("13");
        let (d, p) = doc_at(PAGE, "<f:for e|");
        assert_eq!(labels(&completion(&d, p)), vec!["each"]);
        let (d, p) = doc_at(PAGE, "{f:for(|");
        let l = completion(&d, p);
        for n in ["each", "as", "key", "reverse", "iteration"] {
            assert!(l.iter().any(|i| i.label == n), "{n}");
        }
        let (d, p) = doc_at(PAGE, "<f:for each=\"|");
        assert!(completion(&d, p).is_empty());
        let (d, p) = doc_at(PAGE, &format!("{NS}<my:unknown |"));
        assert!(completion(&d, p).is_empty());
    }

    #[test]
    fn fl2_hover_on_a_project_viewhelper_name_and_argument() {
        let _m = project("13");
        let (d, p) = doc_at(PAGE, &format!("{NS}<my:b|ox title=\"x\" size=\"2\">"));
        let h = hover(&d, p).expect("hover");
        assert!(
            h.markdown.contains("Renders a decorated box"),
            "{}",
            h.markdown
        );
        assert!(
            h.markdown
                .contains("| title | string | yes | Heading of the box |"),
            "{}",
            h.markdown
        );
        assert!(
            h.markdown
                .contains("| theme | string | no | Colour theme |"),
            "{}",
            h.markdown
        );
        let (d, p) = doc_at(PAGE, &format!("{NS}<my:box title=\"x\" si|ze=\"2\">"));
        let h = hover(&d, p).expect("hover");
        assert!(h.markdown.starts_with("**size**"), "{}", h.markdown);
        assert!(h.markdown.contains("Renders a decorated box"));
        let (d, p) = doc_at(PAGE, &format!("{NS}<my:box title=\"x|\">"));
        assert!(hover(&d, p).is_none(), "on a value");
    }

    #[test]
    fn fl2_hover_on_core_and_inline_viewhelpers() {
        let _m = project("13");
        let (d, p) = doc_at(PAGE, "<f:fo|r each=\"{a}\" as=\"i\">");
        let h = hover(&d, p).expect("hover");
        assert!(
            h.markdown.contains("| each | array | yes |"),
            "{}",
            h.markdown
        );
        let (d, p) = doc_at(PAGE, "{items -> f:fo|r(as: 'i')}");
        assert!(hover(&d, p).is_some());
        let (d, p) = doc_at(PAGE, "<f:unknown| />");
        assert!(hover(&d, p).is_none());
        let (d, p) = doc_at(PAGE, "<div cl|ass=\"a\">");
        assert!(hover(&d, p).is_none());
    }

    fn diag14(src: &str) -> Vec<(String, String)> {
        let _m = project("14");
        let (d, _) = doc_at(PAGE, &format!("{src}|"));
        diagnostics(&d)
            .into_iter()
            .map(|x| {
                let r = text::offset(&d.text, x.range.start).expect("start")
                    ..text::offset(&d.text, x.range.end).expect("end");
                (x.code.clone().unwrap_or_default(), d.text[r].to_string())
            })
            .collect()
    }

    #[test]
    fn fl11_underscore_names_and_usage() {
        let got = diag14(
            "<f:variable name=\"_x\" value=\"1\"/><f:for each=\"{a}\" as=\"_i\" key=\"_k\">{_x} {_all} {_i.name} {ok} {a._b}</f:for>{f:variable(name: '_y', value: 1)}",
        );
        let ranges: Vec<&str> = got.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(ranges, vec!["_x", "_i", "_k", "_x", "_i", "_y"], "{got:?}");
        assert!(got.iter().all(|(c, _)| c == "T3-FLD-FLUID5-UNDERSCORE"));
    }

    #[test]
    fn fl11_literal_values_of_the_wrong_type() {
        let got = diag14(
            "<f:for each=\"abc\" as=\"i\" reverse=\"yes\">x</f:for><f:if condition=\"maybe\">x</f:if><f:render partial=\"P\" arguments=\"foo\" optional=\"x\"/>",
        );
        let ranges: Vec<&str> = got.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(ranges, vec!["abc", "yes", "maybe", "foo", "x"], "{got:?}");
        assert!(got.iter().all(|(c, _)| c == "T3-FLD-FLUID5-ARG-TYPE"));
        let ok = diag14(
            "<f:for each=\"{a}\" as=\"i\" reverse=\"true\">x</f:for><f:if condition=\"{a} == 'x'\">x</f:if><f:if condition=\"1\">x</f:if><f:render partial=\"P\" arguments=\"{a: 1}\" optional=\"0\"/>",
        );
        assert!(ok.is_empty(), "{ok:?}");
    }

    #[test]
    fn fl11_only_for_target_14_inside_an_extension_and_for_core_viewhelpers() {
        let src = "<f:variable name=\"_x\" value=\"1\"/>{_x}<my:box title=\"a\" size=\"b\"/>";
        let _m = project("13");
        let (d, _) = doc_at(PAGE, &format!("{src}|"));
        assert!(diagnostics(&d).is_empty(), "target 13");
        let _m = project("14");
        let (mut d, _) = doc_at("/p/site/Templates/Page.html", &format!("{src}|"));
        d.language = "html".into();
        assert!(diagnostics(&d).is_empty(), "outside an extension");
        let (d, _) = doc_at(PAGE, &format!("{NS}<my:box title=\"a\" size=\"b\"/>|"));
        assert!(
            diagnostics(&d).is_empty(),
            "project ViewHelpers are not checked"
        );
    }
}
