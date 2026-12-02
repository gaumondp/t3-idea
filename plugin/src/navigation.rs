//! Extbase and resource navigation glue: controller/template gutter markers (EB-1), icon
//! identifiers (FL-10, SV-4), backend route names (SV-4), partial/layout usages (FL-9) and
//! language-label usages (LB-7).
//!
//! Limits (`shortcut:`):
//! - PHP is scanned as text, not parsed: `Icons.php` / `Routes.php` keys are the string keys at
//!   depth 1 of the first `return [...]` (or `array(...)`); a key built by an expression is missed;
//! - icons registered outside the project tree (vendor, core) are unknown; names with a core
//!   prefix (`actions-`, `apps-`, ...) are never reported;
//! - controllers are matched by file name (`Classes/Controller/<Name>Controller.php`), actions by
//!   `function <name>Action(`; templates by `Resources/Private/Templates/<Name>/<Action>.html`;
//! - usage searches go through `Project::search_text`, are capped at 200 hits and cached by
//!   `Project::generation`; a `.xlf` file runs at most 50 uncached key searches per call, the
//!   remaining keys get no marker until a later call finds them cached; raise the cap when the
//!   host search proves fast enough;
//! - usages of a template file (as opposed to a partial or layout) are not searched.
//!
//! Not wired yet: the coordinator adds the trait impls and the `plugin.toml` providers.

use std::cell::{OnceCell, RefCell};
use std::collections::HashMap;
use std::ops::Range as Span;
use std::rc::Rc;

use openidea_plugin::host::{self, Project};
use openidea_plugin::language_features::Document;
use openidea_plugin::providers::{CompletionItem, CompletionKind, LineMarker};
use openidea_plugin::{Diagnostic, Location, Position, Range, Severity, TextQuery, text};

/// The families of the TYPO3 core icons (`typo3/cms-core` `T3Icons/icons.json`, 13 and 14):
/// an identifier in one of them is never reported.
// shortcut: a project icon named like a core family (`status-foo`) is never checked; list the
// 787 core identifiers if that hides real typos.
const CORE_ICON_PREFIXES: [&str; 16] = [
    "actions-",
    "apps-",
    "avatar-",
    "content-",
    "default-",
    "files-",
    "form-",
    "information-",
    "install-",
    "mimetypes-",
    "miscellaneous-",
    "module-",
    "modulegroup-",
    "overlay-",
    "spinner-",
    "status-",
];
/// Most usages one partial or layout search reports.
const USAGE_LIMIT: u32 = 200;
/// Most uncached key searches one `.xlf` call runs.
const XLF_SEARCH_CAP: usize = 50;

/// A named place in an `Icons.php` or `Routes.php` file.
#[derive(Clone)]
struct Entry {
    name: String,
    at: Location,
}

/// Per-generation index of a project: lazily scanned icon and route files and a usage cache.
#[derive(Default)]
struct Index {
    icons: OnceCell<Vec<Entry>>,
    routes: OnceCell<Vec<Entry>>,
    usages: RefCell<HashMap<String, Rc<Vec<Location>>>>,
    /// Usage searches editor calls asked for, run by [`warm`].
    queued: RefCell<Vec<TextQuery>>,
}

impl Index {
    fn icons(&self, project: &Project) -> &[Entry] {
        self.icons
            .get_or_init(|| scan_files(project, "**/Configuration/Icons.php", true))
    }

    // shortcut: AjaxRoutes.php is read with Routes.php so `getAjaxUrl` resolves too.
    fn routes(&self, project: &Project) -> &[Entry] {
        self.routes
            .get_or_init(|| scan_files(project, "**/Configuration/Backend/*Routes.php", false))
    }

    /// Usages of `query`, searched once per generation. An editor call never searches: it queues
    /// the query for the background (see [`warm`]) and gets nothing for now.
    fn usages(&self, project: &Project, query: TextQuery) -> Rc<Vec<Location>> {
        if let Some(hit) = self.usages.borrow().get(&query.pattern) {
            return hit.clone();
        }
        if crate::index::in_editor() {
            self.queued.borrow_mut().push(query);
            crate::index::request(project);
            return Rc::new(Vec::new());
        }
        let found: Vec<Location> = project
            .search_text(&query, USAGE_LIMIT)
            .map(|r| r.matches.into_iter().map(|m| m.location).collect())
            .unwrap_or_default();
        let found = Rc::new(found);
        self.usages
            .borrow_mut()
            .insert(query.pattern, found.clone());
        found
    }

    fn cached(&self, pattern: &str) -> Option<Rc<Vec<Location>>> {
        self.usages.borrow().get(pattern).cloned()
    }
}

/// Builds the index: icon and route files are scanned here, never in an editor call.
fn build(project: &Project) -> Option<Index> {
    let index = Index::default();
    index.icons(project);
    index.routes(project);
    Some(index)
}

/// Index of the project of `path`, cached per project root and `Project::generation`. An editor
/// call gets the cached index, possibly stale, or `None` (see `crate::index`).
fn cached_index(path: &str) -> Option<(Project, Rc<Index>)> {
    let project = host::project_of(path)?;
    let index = crate::index::cached("navigation", &project, build)?;
    Some((project, index))
}

/// How many usage searches editor calls queued for `project`; never builds.
pub fn queued(project: &Project) -> usize {
    crate::index::peek::<Index>("navigation", project).map_or(0, |i| i.queued.borrow().len())
}

/// Background work for `project`: builds the index, then runs the usage searches editor calls
/// queued. Returns how many searches ran.
pub fn warm(project: &Project) -> usize {
    let Some(index) = crate::index::cached("navigation", project, build) else {
        return 0;
    };
    let queued = std::mem::take(&mut *index.queued.borrow_mut());
    let n = queued.len();
    for query in queued {
        index.usages(project, query);
    }
    n
}

/// Keys of the files matching `glob`; with `built_keys`, also the prefix entries of keys built
/// by concatenation (see [`built_key_prefixes`]).
fn scan_files(project: &Project, glob: &str, built_keys: bool) -> Vec<Entry> {
    let mut out = Vec::new();
    for path in crate::index::find(project, glob, 2000) {
        let Ok(php) = project.read_file(&path) else {
            continue;
        };
        let mut keys = top_level_keys(&php);
        if built_keys {
            keys.extend(built_key_prefixes(&php));
        }
        for (name, span) in keys {
            out.push(Entry {
                name,
                at: Location {
                    path: path.clone(),
                    range: span_range(&php, &span),
                },
            });
        }
    }
    out
}

fn span_range(text_: &str, s: &Span<usize>) -> Range {
    Range::new(text::position(text_, s.start), text::position(text_, s.end))
}

/// String keys (`'key' =>`) at depth 1 of the first `return [...]` / `return array(...)`, with the
/// byte span of the key text. Strings and comments are skipped, so nested keys never leak out.
fn top_level_keys(php: &str) -> Vec<(String, Span<usize>)> {
    let b = php.as_bytes();
    let mut out = Vec::new();
    let Some(ret) = php.find("return") else {
        return out;
    };
    let mut i = ret + "return".len();
    while i < b.len() && b[i].is_ascii_whitespace() {
        i += 1;
    }
    if php[i..].starts_with("array") {
        i += "array".len();
        while i < b.len() && b[i].is_ascii_whitespace() {
            i += 1;
        }
    }
    if i >= b.len() || (b[i] != b'[' && b[i] != b'(') {
        return out;
    }
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'[' | b'(' => depth += 1,
            b']' | b')' => {
                depth = depth.saturating_sub(1);
                if depth == 0 {
                    break;
                }
            }
            b'/' if b.get(i + 1) == Some(&b'/') => i = line_end(b, i),
            b'#' => i = line_end(b, i),
            b'/' if b.get(i + 1) == Some(&b'*') => {
                i = php[i + 2..].find("*/").map_or(b.len(), |e| i + 2 + e + 1);
            }
            q @ (b'\'' | b'"') => {
                let start = i + 1;
                i = start;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                let end = i.min(b.len());
                let mut k = i + 1;
                while k < b.len() && b[k].is_ascii_whitespace() {
                    k += 1;
                }
                if depth == 1 && php[k.min(b.len())..].starts_with("=>") && start <= end {
                    out.push((php[start..end].to_string(), start..end));
                }
            }
            _ => {}
        }
        i += 1;
    }
    out
}

fn line_end(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |p| from + p)
}

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum RefKind {
    Icon,
    Route,
}

/// A quoted identifier in an icon or route position: its kind and the byte span of its value.
fn find_refs(text_: &str) -> Vec<(RefKind, Span<usize>)> {
    let mut out = Vec::new();
    // `<core:icon identifier="x"/>` and `{core:icon(identifier: 'x')}`.
    for (at, _) in text_.match_indices("core:icon") {
        let rest = &text_[at..];
        let end = rest.find(['>', ')']).unwrap_or(rest.len());
        let seg = &rest[..end];
        let Some(k) = seg.find("identifier") else {
            continue;
        };
        let mut p = at + k + "identifier".len();
        p = skip_ws(text_, p);
        if !matches!(text_.as_bytes().get(p), Some(b'=' | b':')) {
            continue;
        }
        if let Some(v) = quoted(text_, skip_ws(text_, p + 1)) {
            out.push((RefKind::Icon, v));
        }
    }
    for (anchor, kind, arrow) in [
        ("getIcon(", RefKind::Icon, false),
        ("'iconIdentifier'", RefKind::Icon, true),
        ("\"iconIdentifier\"", RefKind::Icon, true),
        ("buildUriFromRoute(", RefKind::Route, false),
        ("getAjaxUrl(", RefKind::Route, false),
    ] {
        for (at, _) in text_.match_indices(anchor) {
            let mut p = skip_ws(text_, at + anchor.len());
            if arrow {
                if !text_[p..].starts_with("=>") {
                    continue;
                }
                p = skip_ws(text_, p + 2);
            }
            if let Some(v) = quoted(text_, p) {
                out.push((kind, v));
            }
        }
    }
    out.retain(|(_, v)| !text_[v.clone()].contains(['{', '$']));
    out
}

fn skip_ws(t: &str, mut p: usize) -> usize {
    while p < t.len() && t.as_bytes()[p].is_ascii_whitespace() {
        p += 1;
    }
    p
}

/// Span of the text inside the quote at `p`, when `p` is a quote closed on the same line.
fn quoted(t: &str, p: usize) -> Option<Span<usize>> {
    let q = *t.as_bytes().get(p)?;
    if q != b'\'' && q != b'"' {
        return None;
    }
    let rest = &t[p + 1..];
    let len = rest.find([q as char, '\n'])?;
    (rest.as_bytes()[len] == q).then(|| p + 1..p + 1 + len)
}

fn is_core_icon(name: &str) -> bool {
    CORE_ICON_PREFIXES.iter().any(|p| name.starts_with(p))
}

/// Whether the entry `e` registers `name`: same name, or `e` is a pattern entry (`tx-a-*-icon`,
/// see [`built_key_prefixes`]) whose literal prefix and suffix `name` has.
fn names(e: &Entry, name: &str) -> bool {
    match e.name.split_once('*') {
        Some((prefix, suffix)) => {
            name.len() > prefix.len() + suffix.len()
                && name.starts_with(prefix)
                && name.ends_with(suffix)
        }
        None => e.name == name,
    }
}

/// Keys built by concatenation (`$items['tx-a-' . $icon . '-icon'] = …`): the literal prefix
/// and, when the key ends with one, the literal suffix, as `tx-a-*-icon`, with the span of the
/// prefix literal.
fn built_key_prefixes(php: &str) -> Vec<(String, Span<usize>)> {
    let mut out = Vec::new();
    for (at, _) in php.match_indices('[') {
        let p = skip_ws(php, at + 1);
        let Some(span) = quoted(php, p) else {
            continue;
        };
        if !php[skip_ws(php, span.end + 1)..].starts_with('.') || span.is_empty() {
            continue;
        }
        // The rest of the key, up to its `]` on the same line: `. $icon . '-icon'`.
        let rest = &php[span.end + 1..];
        let rest = &rest[..rest.find([']', '\n']).unwrap_or(rest.len())];
        out.push((
            format!("{}*{}", &php[span.clone()], suffix_literal(rest.trim_end())),
            span,
        ));
    }
    out
}

/// The quoted literal `expr` ends with (`'-icon'` in `. $icon . '-icon'`), or nothing.
fn suffix_literal(expr: &str) -> &str {
    let Some(q) = expr.chars().last().filter(|c| matches!(c, '\'' | '"')) else {
        return "";
    };
    let body = &expr[..expr.len() - 1];
    body.rfind(q).map_or("", |start| &body[start + 1..])
}

fn location(doc_path: &str, line: u32) -> Location {
    let p = Position { line, character: 0 };
    Location {
        path: doc_path.to_string(),
        range: Range::new(p, p),
    }
}

/// FL-10 / SV-4: Go to Declaration from an icon identifier or route name to its key in
/// `Icons.php` / `Routes.php`.
pub fn definition_at(doc: &Document, at: Position) -> Vec<Location> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some((kind, span)) = find_refs(&doc.text)
        .into_iter()
        .find(|(_, s)| s.start <= offset && offset <= s.end)
    else {
        return Vec::new();
    };
    let Some((project, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    let name = &doc.text[span];
    let entries = match kind {
        RefKind::Icon => index.icons(&project),
        RefKind::Route => index.routes(&project),
    };
    entries
        .iter()
        .filter(|e| names(e, name))
        .map(|e| e.at.clone())
        .collect()
}

/// FL-10 / SV-4: icon identifiers or route names offered inside the quotes of those references.
pub fn completion(doc: &Document, at: Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some((kind, span)) = find_refs(&doc.text)
        .into_iter()
        .find(|(_, s)| s.start <= offset && offset <= s.end)
    else {
        return Vec::new();
    };
    let Some((project, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    let (entries, what) = match kind {
        RefKind::Icon => (index.icons(&project), "icon"),
        RefKind::Route => (index.routes(&project), "route"),
    };
    let replace = span_range(&doc.text, &span);
    entries
        .iter()
        .filter(|e| !e.name.contains('*'))
        .map(|e| {
            let mut item = CompletionItem::new(&e.name, CompletionKind::Value);
            item.detail = Some(format!("{what} from {}", e.at.path));
            item.replace = Some(replace);
            item
        })
        .collect()
}

/// FL-10: a warning on an icon identifier no `Icons.php` of the project registers, unless it is a
/// core identifier.
pub fn diagnostics(doc: &Document) -> Vec<Diagnostic> {
    if !doc.text.contains("con") {
        return Vec::new();
    }
    let refs: Vec<_> = find_refs(&doc.text)
        .into_iter()
        .filter(|(k, s)| {
            *k == RefKind::Icon
                && !doc.text[s.clone()].is_empty()
                && !is_core_icon(&doc.text[s.clone()])
        })
        .collect();
    if refs.is_empty() {
        return Vec::new();
    }
    let Some((project, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    let known = index.icons(&project);
    refs.into_iter()
        .filter(|(_, s)| !known.iter().any(|e| names(e, &doc.text[s.clone()])))
        .map(|(_, s)| {
            let mut d = Diagnostic::new(
                span_range(&doc.text, &s),
                Severity::Warning,
                format!("Unknown icon identifier '{}'", &doc.text[s]),
            );
            d.code = Some("T3-ICON-UNKNOWN".into());
            d
        })
        .collect()
}

/// EB-1, FL-9 and LB-7 gutter markers for the document, by its path.
pub fn line_markers(doc: &Document) -> Vec<LineMarker> {
    let path = doc.path.as_str();
    if doc.language == "php" {
        if let Some((root, name)) = split_controller(path) {
            return controller_markers(doc, root, name);
        }
        return Vec::new();
    }
    if let Some((root, rel)) = split_at_dir(path, "/Resources/Private/Templates/") {
        return template_marker(doc, root, rel);
    }
    if let Some((root, rel)) = split_at_dir(path, "/Resources/Private/Partials/") {
        return usage_marker(doc, root, rel, Usage::Partial);
    }
    if let Some((root, rel)) = split_at_dir(path, "/Resources/Private/Layouts/") {
        return usage_marker(doc, root, rel, Usage::Layout);
    }
    if path.ends_with(".xlf") {
        return xlf_markers(doc);
    }
    Vec::new()
}

/// `(extension root, controller name)` of `<root>/Classes/Controller/<Name>Controller.php`.
fn split_controller(path: &str) -> Option<(&str, &str)> {
    let (root, rel) = path.split_once("/Classes/Controller/")?;
    let file = rel.rsplit('/').next()?;
    let name = file.strip_suffix("Controller.php")?;
    (!name.is_empty()).then_some((root, name))
}

fn split_at_dir<'a>(path: &'a str, dir: &str) -> Option<(&'a str, &'a str)> {
    path.split_once(dir)
}

/// `(byte span of the action name without the `Action` suffix)` of every `function xAction(`.
fn action_methods(php: &str) -> Vec<(String, Span<usize>)> {
    let mut out = Vec::new();
    for (at, _) in php.match_indices("function ") {
        let start = at + "function ".len();
        let len = php[start..]
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(php.len() - start);
        let ident = &php[start..start + len];
        let Some(base) = ident.strip_suffix("Action") else {
            continue;
        };
        if base.is_empty() || base.starts_with("initialize") {
            continue;
        }
        if php[start + len..].trim_start().starts_with('(') {
            out.push((base.to_string(), start..start + len));
        }
    }
    out
}

fn ucfirst(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

fn lcfirst(s: &str) -> String {
    let mut c = s.chars();
    c.next()
        .map(|f| f.to_lowercase().chain(c).collect())
        .unwrap_or_default()
}

/// EB-1: each action of a controller marks its existing template.
fn controller_markers(doc: &Document, root: &str, name: &str) -> Vec<LineMarker> {
    let Some(project) = host::project_of(&doc.path) else {
        return Vec::new();
    };
    let mut out = Vec::new();
    for (action, span) in action_methods(&doc.text) {
        let rel = format!("Templates/{name}/{}.html", ucfirst(&action));
        let template = format!("{root}/Resources/Private/{rel}");
        if crate::index::contains(&project, &template) {
            out.push(LineMarker {
                line: text::position(&doc.text, span.start).line,
                icon: Some("navigate".into()),
                tooltip: format!("Template {rel}"),
                target: Some(location(&template, 0)),
            });
        }
    }
    out
}

/// EB-1: line 0 of `Templates/<Name>/<Action>.html` marks the controller action.
fn template_marker(doc: &Document, root: &str, rel: &str) -> Vec<LineMarker> {
    let Some((name, file)) = rel.split_once('/') else {
        return Vec::new();
    };
    let Some(action) = file.strip_suffix(".html").filter(|a| !a.contains('/')) else {
        return Vec::new();
    };
    let Some(project) = host::project_of(&doc.path) else {
        return Vec::new();
    };
    let want = format!("{}Action", lcfirst(action));
    let prefix = format!("{root}/Classes/Controller/");
    let file = format!("{name}Controller.php");
    let candidates = crate::index::find(&project, &format!("**/{file}"), 50);
    for path in candidates.iter().filter(|p| p.starts_with(&prefix)) {
        let Ok(php) = project.read_file(path) else {
            continue;
        };
        if let Some((_, span)) = action_methods(&php)
            .into_iter()
            .find(|(a, _)| format!("{a}Action") == want)
        {
            return vec![LineMarker {
                line: 0,
                icon: Some("navigate".into()),
                tooltip: format!("Controller action {name}Controller::{want}"),
                target: Some(Location {
                    path: path.clone(),
                    range: span_range(&php, &span),
                }),
            }];
        }
    }
    Vec::new()
}

#[derive(Clone, Copy)]
enum Usage {
    Partial,
    Layout,
}

fn regex_escape(s: &str) -> String {
    let mut out = String::new();
    for c in s.chars() {
        if r"\.+*?()|[]{}^$".contains(c) {
            out.push('\\');
        }
        out.push(c);
    }
    out
}

fn html_query(pattern: String) -> TextQuery {
    TextQuery {
        pattern,
        regex: true,
        case_sensitive: true,
        whole_word: false,
        include: vec!["**/*.html".into()],
        exclude: Vec::new(),
    }
}

fn usage_label(n: usize) -> String {
    let more = if n as u32 >= USAGE_LIMIT { "+" } else { "" };
    format!("{n}{more} usage{}", if n == 1 { "" } else { "s" })
}

/// FL-9 / LB-7: line 0 of a partial or layout lists its usages and opens the first one.
fn usage_marker(doc: &Document, _root: &str, rel: &str, kind: Usage) -> Vec<LineMarker> {
    let Some(name) = rel.strip_suffix(".html") else {
        return Vec::new();
    };
    let Some((project, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    // Fluid ucfirst()s the name, so `partial="row"` uses Row.html: the first letter is either case.
    let mut chars = name.chars();
    let n = match chars.next() {
        Some(f) if f.is_alphabetic() => format!(
            "[{}{}]{}",
            f.to_uppercase(),
            f.to_lowercase(),
            regex_escape(chars.as_str())
        ),
        _ => regex_escape(name),
    };
    let pattern = match kind {
        Usage::Partial => format!(r#"partial\s*[=:]\s*["']{n}["']"#),
        Usage::Layout => format!(r#"(layout\s+name\s*=|layout\(\s*name\s*:)\s*["']{n}["']"#),
    };
    let found = index.usages(&project, html_query(pattern));
    let Some(first) = found.first() else {
        return Vec::new();
    };
    vec![LineMarker {
        line: 0,
        icon: Some("navigate".into()),
        tooltip: usage_label(found.len()),
        target: Some(first.clone()),
    }]
}

/// `true` for `de.locallang.xlf`-style translation files (language code prefix).
fn is_translation_file(file: &str) -> bool {
    let Some((code, _)) = file.split_once('.') else {
        return false;
    };
    let mut parts = code.split('_');
    let lang = parts.next().unwrap_or("");
    lang.len() == 2
        && lang.bytes().all(|b| b.is_ascii_lowercase())
        && parts.all(|p| p.len() == 2 && p.bytes().all(|b| b.is_ascii_uppercase()))
        && file.matches('.').count() >= 2
}

/// LB-7: a marker on each `<trans-unit id>` line of a default `.xlf` whose key is used.
fn xlf_markers(doc: &Document) -> Vec<LineMarker> {
    let file = doc.path.rsplit('/').next().unwrap_or("");
    if is_translation_file(file) {
        return Vec::new();
    }
    let Some((project, index)) = cached_index(&doc.path) else {
        return Vec::new();
    };
    let file_re = regex_escape(file);
    let mut searches = 0;
    let mut out = Vec::new();
    for (line, l) in doc.text.lines().enumerate() {
        let Some(key) = trans_unit_id(l) else {
            continue;
        };
        let k = regex_escape(key);
        let pattern = format!(r#"({file_re}:{k}\b|\bkey\s*[=:]\s*["']{k}["'])"#);
        let found = match index.cached(&pattern) {
            Some(f) => f,
            None if searches < XLF_SEARCH_CAP => {
                searches += 1;
                let mut q = html_query(pattern);
                q.include = vec![
                    "**/*.html".into(),
                    "**/*.php".into(),
                    "**/*.typoscript".into(),
                ];
                index.usages(&project, q)
            }
            None => continue,
        };
        if let Some(first) = found.first() {
            out.push(LineMarker {
                line: line as u32,
                icon: Some("navigate".into()),
                tooltip: format!("Label '{key}': {}", usage_label(found.len())),
                target: Some(first.clone()),
            });
        }
    }
    out
}

/// The `id` of a `<trans-unit id="...">` on this line.
fn trans_unit_id(line: &str) -> Option<&str> {
    let rest = &line[line.find("<trans-unit")?..];
    let rest = &rest[rest.find("id=")? + 3..];
    let q = rest.chars().next().filter(|c| matches!(c, '"' | '\''))?;
    let rest = &rest[1..];
    Some(&rest[..rest.find(q)?]).filter(|k| !k.is_empty())
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::{TextMatch, TextSearch};
    use std::cell::Cell;

    const EXT: &str = "/p/packages/shop";
    const ICONS: &str = "<?php\n\nreturn [\n    // 'commented' => [],\n    'shop-logo' => [\n        'provider' => X::class,\n        'source' => 'EXT:shop/a.svg',\n    ],\n    'shop-cart' => ['provider' => X::class],\n];\n";
    const ROUTES: &str = "<?php\nreturn [\n    'shop_report' => ['path' => '/shop/report', 'target' => R::class . '::run'],\n];\n";
    const CONTROLLER: &str = "<?php\nnamespace V\\Shop\\Controller;\n\nclass ItemController\n{\n    public function listAction(): ResponseInterface\n    {\n    }\n\n    public function showAction(Item $item)\n    {\n    }\n\n    public function initializeShowAction()\n    {\n    }\n\n    public function noTemplateAction()\n    {\n    }\n}\n";

    fn setup() -> MockHost {
        let m = MockHost::install();
        m.set_project_root(Some("/p"));
        m.add_file(
            &format!("{EXT}/Classes/Controller/ItemController.php"),
            CONTROLLER,
        );
        m.add_file(
            &format!("{EXT}/Resources/Private/Templates/Item/List.html"),
            "<f:layout />",
        );
        m.add_file(
            &format!("{EXT}/Resources/Private/Templates/Item/Show.html"),
            "x",
        );
        m.add_file(&format!("{EXT}/Configuration/Icons.php"), ICONS);
        m.add_file(&format!("{EXT}/Configuration/Backend/Routes.php"), ROUTES);
        m
    }

    fn doc(path: &str, language: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: language.into(),
            version: 1,
            text: text.into(),
        }
    }

    fn at(text: &str, needle: &str, delta: usize) -> Position {
        text::position(text, text.find(needle).expect("needle") + delta)
    }

    fn hit(path: &str, line: u32) -> TextMatch {
        TextMatch {
            location: location(path, line),
            line: String::new(),
        }
    }

    #[test]
    fn scanner_reads_only_top_level_string_keys() {
        let keys: Vec<String> = top_level_keys(ICONS).into_iter().map(|k| k.0).collect();
        assert_eq!(keys, ["shop-logo", "shop-cart"]);
        let old = "<?php return array('a' => 'x', 'b' => array('c' => 1));";
        let keys: Vec<String> = top_level_keys(old).into_iter().map(|k| k.0).collect();
        assert_eq!(keys, ["a", "b"]);
        assert!(top_level_keys("<?php echo 1;").is_empty());
        assert!(
            top_level_keys("<?php return [ 'a' => ").len() <= 1,
            "truncated input never panics"
        );
    }

    #[test]
    fn eb1_controller_action_marks_its_existing_template() {
        let _m = setup();
        let path = format!("{EXT}/Classes/Controller/ItemController.php");
        let got = line_markers(&doc(&path, "php", CONTROLLER));
        let lines: Vec<u32> = got.iter().map(|m| m.line).collect();
        assert_eq!(
            lines,
            [5, 9],
            "list and show only: no template for noTemplate, initialize skipped"
        );
        assert_eq!(
            got[0].target.as_ref().unwrap().path,
            format!("{EXT}/Resources/Private/Templates/Item/List.html")
        );
        assert!(got[0].tooltip.contains("Item/List.html"));
    }

    #[test]
    fn eb1_other_php_files_get_no_marker() {
        let _m = setup();
        let path = format!("{EXT}/Classes/Domain/Item.php");
        assert!(line_markers(&doc(&path, "php", CONTROLLER)).is_empty());
    }

    #[test]
    fn eb1_template_marks_its_controller_action() {
        let _m = setup();
        let path = format!("{EXT}/Resources/Private/Templates/Item/Show.html");
        let got = line_markers(&doc(&path, "html", "x"));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].line, 0);
        let t = got[0].target.as_ref().unwrap();
        assert_eq!(
            t.path,
            format!("{EXT}/Classes/Controller/ItemController.php")
        );
        assert_eq!(t.range.start.line, 9);
        let none = format!("{EXT}/Resources/Private/Templates/Item/Other.html");
        assert!(line_markers(&doc(&none, "html", "x")).is_empty());
    }

    #[test]
    fn fl10_icon_definition_in_fluid_tag_inline_and_php() {
        let _m = setup();
        let html = "<core:icon identifier=\"shop-logo\" />\n{core:icon(identifier: 'shop-cart')}\n";
        let d = doc(
            "/p/packages/shop/Resources/Private/Partials/A.html",
            "html",
            html,
        );
        let got = definition_at(&d, at(html, "shop-logo", 2));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, format!("{EXT}/Configuration/Icons.php"));
        assert_eq!(got[0].range.start.line, 4);
        let got = definition_at(&d, at(html, "shop-cart", 9));
        assert_eq!(got[0].range.start.line, 8);
        let php = "$f->getIcon('shop-logo', Icon::SIZE_SMALL);\n'iconIdentifier' => 'shop-cart',\n";
        let p = doc("/p/packages/shop/Classes/X.php", "php", php);
        assert_eq!(definition_at(&p, at(php, "shop-logo", 1)).len(), 1);
        assert_eq!(definition_at(&p, at(php, "'shop-cart'", 3)).len(), 1);
        assert!(definition_at(&p, at(php, "getIcon", 1)).is_empty());
    }

    #[test]
    fn fl10_icon_completion_offers_identifiers_inside_the_quotes_only() {
        let _m = setup();
        let html = "<core:icon identifier=\"\" />";
        let d = doc("/p/a.html", "html", html);
        let got = completion(&d, at(html, "\"\"", 1), None);
        let labels: Vec<&str> = got.iter().map(|c| c.label.as_str()).collect();
        assert_eq!(labels, ["shop-logo", "shop-cart"]);
        assert!(completion(&d, at(html, "core", 1), None).is_empty());
    }

    #[test]
    fn fl10_unknown_icon_warns_but_core_and_known_do_not() {
        let _m = setup();
        let html = "<core:icon identifier=\"shop-logo\"/><core:icon identifier=\"actions-edit\"/><core:icon identifier=\"mimetypes-x\"/><core:icon identifier=\"gone\"/>";
        let got = diagnostics(&doc("/p/a.html", "html", html));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].severity, Severity::Warning);
        assert!(got[0].message.contains("gone"));
        assert_eq!(got[0].code.as_deref(), Some("T3-ICON-UNKNOWN"));
        let dynamic = "<core:icon identifier=\"{name}\"/>";
        assert!(diagnostics(&doc("/p/a.html", "html", dynamic)).is_empty());
    }

    #[test]
    fn fl10_every_core_icon_family_is_known() {
        let _m = setup();
        // The 16 families of typo3/cms-core Resources/Public/Icons/T3Icons/icons.json.
        let html = "<core:icon identifier=\"status-user-frontend\"/><core:icon identifier=\"avatar-default\"/><core:icon identifier=\"files-folder\"/><core:icon identifier=\"form-text\"/><core:icon identifier=\"install-scan-extensions\"/><core:icon identifier=\"modulegroup-web\"/><core:icon identifier=\"default-not-found\"/><core:icon identifier=\"information-typo3-version\"/><core:icon identifier=\"miscellaneous-placeholder\"/>";
        let got = diagnostics(&doc("/p/a.html", "html", html));
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn fl10_icon_keys_built_in_a_loop_are_known_by_their_prefix() {
        let m = setup();
        let looped = "<?php\n$list = ['a', 'pguDashboard'];\n$items = [];\nforeach ($list as $icon) {\n    $items['tx-widgets-' . $icon . '-icon'] = ['provider' => X::class];\n}\nreturn $items;\n";
        m.add_file("/p/packages/widgets/Configuration/Icons.php", looped);
        let html = "<core:icon identifier=\"tx-widgets-pguDashboard-icon\"/><core:icon identifier=\"tx-other-x\"/><core:icon identifier=\"tx-widgets-tpyo\"/>";
        let d = doc("/p/a.html", "html", html);
        let got = diagnostics(&d);
        assert_eq!(got.len(), 2, "{got:?}");
        assert!(got[0].message.contains("tx-other-x"));
        assert!(
            got[1].message.contains("tx-widgets-tpyo"),
            "the literal suffix `-icon` is required too"
        );
        let empty = "<core:icon identifier=\"\" />";
        let labels: Vec<String> =
            completion(&doc("/p/a.html", "html", empty), at(empty, "\"\"", 1), None)
                .into_iter()
                .map(|c| c.label)
                .collect();
        assert_eq!(
            labels,
            ["shop-logo", "shop-cart"],
            "a prefix is not an identifier"
        );
        let got = definition_at(&d, at(html, "pguDashboard", 0));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].range.start.line, 4);
    }

    #[test]
    fn sv4_route_definition_and_completion() {
        let _m = setup();
        let php = "$u->buildUriFromRoute('shop_report');\n$r = $ur->getAjaxUrl('');\n";
        let d = doc("/p/packages/shop/Classes/X.php", "php", php);
        let got = definition_at(&d, at(php, "shop_report", 2));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            got[0].path,
            format!("{EXT}/Configuration/Backend/Routes.php")
        );
        assert_eq!(got[0].range.start.line, 2);
        let items = completion(&d, at(php, "getAjaxUrl('", 12), None);
        assert_eq!(items.len(), 1);
        assert_eq!(items[0].label, "shop_report");
    }

    fn partial(name: &str) -> String {
        format!("{EXT}/Resources/Private/Partials/{name}.html")
    }

    #[test]
    fn fl9_partial_marker_counts_usages_and_targets_the_first() {
        let m = setup();
        m.on_search(|q, _| {
            Ok(TextSearch {
                matches: if q.pattern.contains("[Ff]oo/Bar") {
                    vec![hit("/p/a.html", 3), hit("/p/b.html", 7)]
                } else {
                    Vec::new()
                },
                limit_hit: false,
            })
        });
        let got = line_markers(&doc(&partial("Foo/Bar"), "html", ""));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].line, 0);
        assert_eq!(got[0].tooltip, "2 usages");
        assert_eq!(got[0].target.as_ref().unwrap().path, "/p/a.html");
        assert!(line_markers(&doc(&partial("Unused"), "html", "")).is_empty());
    }

    #[test]
    fn fl9_layout_marker_and_pattern() {
        let m = setup();
        let seen = Rc::new(RefCell::new(String::new()));
        let s = seen.clone();
        m.on_search(move |q, _| {
            *s.borrow_mut() = q.pattern.clone();
            Ok(TextSearch {
                matches: vec![hit("/p/a.html", 0)],
                limit_hit: false,
            })
        });
        let path = format!("{EXT}/Resources/Private/Layouts/Default.html");
        let got = line_markers(&doc(&path, "html", ""));
        assert_eq!(got[0].tooltip, "1 usage");
        assert!(seen.borrow().contains("layout"), "{}", seen.borrow());
        // Fluid ucfirst()s the name: `name="default"` uses Default.html too.
        assert!(seen.borrow().contains("[Dd]efault"), "{}", seen.borrow());
    }

    #[test]
    fn fl9_usages_are_searched_once_per_generation() {
        let m = setup();
        let calls = Rc::new(Cell::new(0));
        let c = calls.clone();
        m.on_search(move |_, _| {
            c.set(c.get() + 1);
            Ok(TextSearch {
                matches: vec![hit("/p/a.html", 1)],
                limit_hit: false,
            })
        });
        let d = doc(&partial("Foo"), "html", "");
        line_markers(&d);
        line_markers(&d);
        assert_eq!(calls.get(), 1);
        m.bump_project_generation("/p");
        line_markers(&d);
        assert_eq!(calls.get(), 2);
    }

    const XLF: &str = "<xliff>\n<file>\n<body>\n<trans-unit id=\"title\">\n<source>T</source>\n</trans-unit>\n<trans-unit id=\"unused\">\n</trans-unit>\n</body>\n</file>\n</xliff>\n";

    fn xlf_path(file: &str) -> String {
        format!("{EXT}/Resources/Private/Language/{file}")
    }

    #[test]
    fn lb7_only_used_keys_of_a_default_xlf_get_a_marker() {
        let m = setup();
        m.on_search(|q, _| {
            Ok(TextSearch {
                matches: if q.pattern.contains("title") {
                    vec![hit("/p/a.html", 2)]
                } else {
                    Vec::new()
                },
                limit_hit: false,
            })
        });
        let got = line_markers(&doc(&xlf_path("locallang.xlf"), "xml", XLF));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].line, 3);
        assert!(got[0].tooltip.contains("title"));
        assert!(line_markers(&doc(&xlf_path("de.locallang.xlf"), "xml", XLF)).is_empty());
    }

    #[test]
    fn lb7_search_count_is_capped_per_call() {
        let m = setup();
        let calls = Rc::new(Cell::new(0));
        let c = calls.clone();
        m.on_search(move |_, _| {
            c.set(c.get() + 1);
            Ok(TextSearch {
                matches: vec![hit("/p/a.html", 1)],
                limit_hit: false,
            })
        });
        let units: String = (0..80)
            .map(|i| format!("<trans-unit id=\"k{i}\">\n"))
            .collect();
        let d = doc(&xlf_path("locallang.xlf"), "xml", &units);
        assert_eq!(line_markers(&d).len(), 50);
        assert_eq!(calls.get(), 50);
        assert_eq!(
            line_markers(&d).len(),
            80,
            "second call: 50 cached + 30 new searches"
        );
        assert_eq!(calls.get(), 80);
    }
}

#[cfg(test)]
mod real_tree {
    use super::*;
    use openidea_plugin::mock::MockHost;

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
            } else if (name.ends_with(".php") || name.ends_with(".html") || name.ends_with(".xlf"))
                && let Ok(t) = std::fs::read_to_string(&p)
            {
                let path = p.to_string_lossy().to_string();
                mock.add_file(&path, &t);
                files.push(path);
            }
        }
    }

    /// Prints counts and timings only, never file content.
    #[test]
    #[ignore]
    fn real_tree_smoke() {
        use std::time::Instant;
        let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
            eprintln!("T3_PROJECT_ROOT unset: skipped");
            return;
        };
        let mock = MockHost::install();
        mock.set_project_root(Some(&root));
        let mut files = Vec::new();
        feed(&mock, std::path::Path::new(&root), &mut files);
        let project = host::project_of(&format!("{root}/x")).expect("project");
        let t = Instant::now();
        let icons = scan_files(&project, "**/Configuration/Icons.php", true);
        let routes = scan_files(&project, "**/Configuration/Backend/*Routes.php", false);
        println!(
            "icons: {}, routes: {}, scan {:?}",
            icons.len(),
            routes.len(),
            t.elapsed()
        );
        let (mut controllers, mut markers, mut slowest) = (0, 0, std::time::Duration::ZERO);
        let (mut templates, mut template_markers) = (0, 0);
        let (mut refs, mut unknown) = (0, 0);
        for f in &files {
            let Ok(text) = std::fs::read_to_string(f) else {
                continue;
            };
            let language = if f.ends_with(".php") { "php" } else { "html" };
            let d = Document {
                path: f.clone(),
                language: language.into(),
                version: 1,
                text,
            };
            let t = Instant::now();
            if split_controller(f).is_some() && language == "php" {
                controllers += 1;
                markers += line_markers(&d).len();
            } else if f.contains("/Resources/Private/Templates/") && language == "html" {
                templates += 1;
                template_markers += line_markers(&d).len();
            }
            refs += find_refs(&d.text).len();
            unknown += diagnostics(&d).len();
            slowest = slowest.max(t.elapsed());
        }
        println!(
            "controllers: {controllers}, markers: {markers}; templates: {templates}, markers: {template_markers}; icon/route refs: {refs}, unknown icons: {unknown}; slowest file {slowest:?}"
        );
    }
}
