//! SV-1: scan a `Services.yaml` text.
//!
//! This is a small indentation-based scanner, not a YAML parser. Accepted subset:
//! - spaces for indentation (tabs are not indentation); `#` comments; plain, `'single'` and `"double"` scalars
//!   (double-quoted escapes are not decoded: the text is reported raw);
//! - a top-level `services:` mapping; its first indented line sets the service indent;
//! - service entries `Key:` at that indent, optionally with an inline value (`Key: '@other'`, `Key: { class: X }`);
//! - child `key: value`, lists (`- item`, also at the same indent as the key), flow lists `[a, b]`
//!   and flow maps `{ a: b }` (one line only);
//! - `tags:` as block list of mappings (`- name: x` plus deeper keys), of flow maps or of bare names.
//!
//! Not supported: anchors/aliases (`&`, `*`), multi-line flow collections, block scalars (`|`, `>`),
//! multiple documents, `imports:`. Any such line is skipped without error.
//! shortcut: `@` is treated as a service reference at any scalar start, so a plain string
//! beginning with `@` that is not a reference is reported as one; upgrade with a real YAML parser if that matters.

use std::ops::Range;

/// Kind of a reported item.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ServiceItemKind {
    /// Service id key such as `Vendor\Ext\Service\Foo` (any key not starting with `_`).
    ServiceId,
    /// Resource block key ending with a backslash, such as `Vendor\Ext\`.
    ResourceBlock,
    /// `resource:` path value.
    ResourcePath,
    /// `exclude:` path value (string, flow list or block list items).
    ExcludePath,
    /// `@service` reference. The range covers the id only (without `@` and optional `?`).
    ServiceRef,
    /// `class:` value.
    ClassValue,
    /// `method:` value inside `tags`.
    TagMethod,
    /// `alias:` target (a leading `@` is excluded from the range).
    AliasTarget,
}

/// One reported item with its text and byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ServiceItem {
    /// What it is.
    pub kind: ServiceItemKind,
    /// Byte range of the value, quotes excluded.
    pub range: Range<usize>,
    /// The value text.
    pub text: String,
}

/// One tag of a service.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceTag {
    /// Tag `name` (empty when absent).
    pub name: String,
    /// All properties as `(key, value)`, raw text without quotes, in order. Includes `name`.
    pub props: Vec<(String, String)>,
    /// Full lines of the tag item, newline included.
    pub range: Range<usize>,
}

/// One service entry.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServiceEntry {
    /// The key (service id).
    pub id: String,
    /// Range of the key text.
    pub id_range: Range<usize>,
    /// True for a resource block (`Vendor\Ext\:`).
    pub is_resource_block: bool,
    /// Full lines of the entry, newline included.
    pub range: Range<usize>,
    /// Explicit `class:` value.
    pub class: Option<String>,
    /// Entry-level `public:` value.
    pub public: Option<bool>,
    /// Entry-level `autoconfigure:` value.
    pub autoconfigure: Option<bool>,
    /// Tags in order.
    pub tags: Vec<ServiceTag>,
    /// Full lines of the `tags:` key and its items.
    pub tags_range: Option<Range<usize>>,
    /// Full line of `public:`.
    pub public_range: Option<Range<usize>>,
    /// Number of child keys of the entry (`tags`, `public`, `class`, ...).
    pub key_count: usize,
    /// Offset just after the `:` of the entry's key.
    pub key_end: usize,
    /// End of the entry's last line, before its line break.
    pub content_end: usize,
}

/// Result of a scan.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ServicesScan {
    /// Items in document order.
    pub items: Vec<ServiceItem>,
    /// Entries in document order (`_defaults` and `_instanceof` excluded).
    pub entries: Vec<ServiceEntry>,
    /// True when `_defaults` sets `autoconfigure: true`.
    pub defaults_autoconfigure: bool,
}

/// Scans a `Services.yaml` text. Never panics.
pub fn scan_services(text: &str) -> ServicesScan {
    let mut sc = Scanner::default();
    let mut off = 0;
    for raw in text.split_inclusive('\n') {
        sc.line(off, raw);
        off += raw.len();
    }
    sc.finish_entry();
    let mut scan = sc.scan;
    let alias_ranges: Vec<Range<usize>> = scan
        .items
        .iter()
        .filter(|i| i.kind == ServiceItemKind::AliasTarget)
        .map(|i| i.range.clone())
        .collect();
    scan.items
        .retain(|i| !(i.kind == ServiceItemKind::ServiceRef && alias_ranges.contains(&i.range)));
    scan
}

#[derive(Default)]
struct Scanner {
    scan: ServicesScan,
    in_services: bool,
    in_defaults: bool,
    svc_indent: Option<usize>,
    child_indent: Option<usize>,
    cur: Option<ServiceEntry>,
    /// Open block list: key name and the key's indent.
    list: Option<(String, usize)>,
    tag_item_indent: Option<usize>,
    /// End of the current line, before its line break.
    content_end: usize,
}

impl Scanner {
    fn line(&mut self, off: usize, raw: &str) {
        let line_end = off + raw.len();
        let content = raw.trim_end_matches(['\n', '\r']);
        self.content_end = off + content.len();
        let ind = content.bytes().take_while(|&c| c == b' ').count();
        let rest = &content[ind..];
        let body = rest[..comment_start(rest)].trim_end();
        if body.is_empty() || (ind == 0 && (body.starts_with("---") || body.starts_with("..."))) {
            return;
        }
        let bs = off + ind;
        if ind == 0 && !body.starts_with('-') {
            self.finish_entry();
            self.in_services = split_key(body).is_some_and(|(k, _)| &body[k] == "services");
            self.in_defaults = false;
            self.svc_indent = None;
            return;
        }
        if !self.in_services {
            return;
        }
        let svc = *self.svc_indent.get_or_insert(ind);
        if ind < svc {
            self.finish_entry();
            self.in_defaults = false;
        } else if ind == svc && !body.starts_with('-') {
            self.service_key(off, line_end, bs, body);
        } else {
            self.child(off, line_end, ind, bs, body);
        }
        scan_refs(&mut self.scan.items, bs, body);
    }

    /// The current entry; callers check `self.cur.is_some()` first.
    fn entry(&mut self) -> &mut ServiceEntry {
        self.cur.get_or_insert_with(Default::default)
    }

    fn finish_entry(&mut self) {
        if let Some(e) = self.cur.take() {
            self.scan.entries.push(e);
        }
        self.list = None;
        self.tag_item_indent = None;
        self.child_indent = None;
    }

    fn service_key(&mut self, off: usize, line_end: usize, bs: usize, body: &str) {
        self.finish_entry();
        self.in_defaults = false;
        let Some((k, v)) = split_key(body) else {
            return;
        };
        let key = &body[k.clone()];
        if key.starts_with('_') {
            self.in_defaults = key == "_defaults";
            return;
        }
        let block = key.ends_with('\\');
        let range = bs + k.start..bs + k.end;
        self.scan.items.push(ServiceItem {
            kind: if block {
                ServiceItemKind::ResourceBlock
            } else {
                ServiceItemKind::ServiceId
            },
            range: range.clone(),
            text: key.to_string(),
        });
        self.cur = Some(ServiceEntry {
            id: key.to_string(),
            id_range: range,
            is_resource_block: block,
            range: off..line_end,
            key_end: bs + v,
            content_end: self.content_end,
            ..Default::default()
        });
        let value = body[v..].trim_start();
        if value.starts_with('{') {
            let abs = bs + body.len() - value.len();
            self.flow_map(abs, value, false);
        }
    }

    fn child(&mut self, off: usize, line_end: usize, ind: usize, bs: usize, body: &str) {
        if self.in_defaults {
            if split_key(body)
                .is_some_and(|(k, v)| &body[k] == "autoconfigure" && body[v..].trim() == "true")
            {
                self.scan.defaults_autoconfigure = true;
            }
            return;
        }
        if self.cur.is_none() {
            return;
        }
        self.entry().range.end = line_end;
        let content_end = self.content_end;
        self.entry().content_end = content_end;
        if let Some((_, ki)) = &self.list
            && (ind < *ki || (ind == *ki && !body.starts_with('-')))
        {
            self.list = None;
            self.tag_item_indent = None;
        }
        let child_indent = *self.child_indent.get_or_insert(ind);
        let in_tags = self.list.as_ref().is_some_and(|(k, _)| k == "tags");
        if in_tags {
            if let Some(r) = self.entry().tags_range.as_mut() {
                r.end = line_end;
            }
            let new_item = body.starts_with('-') && self.tag_item_indent.is_none_or(|i| i == ind);
            if let Some(t) = self.entry().tags.last_mut().filter(|_| !new_item) {
                t.range.end = line_end;
            }
        }
        if !body.starts_with('-') && ind == child_indent {
            self.entry().key_count += 1;
            let Some((k, v)) = split_key(body) else {
                return;
            };
            let name = body[k].to_string();
            let value = body[v..].trim_start();
            let abs = bs + body.len() - value.len();
            self.list = None;
            self.tag_item_indent = None;
            if value.is_empty() {
                self.list = Some((name.clone(), ind));
                if name == "tags" {
                    self.entry().tags_range = Some(off..line_end);
                }
                return;
            }
            match name.as_str() {
                "public" => {
                    self.entry().public = parse_bool(value);
                    self.entry().public_range = Some(off..line_end);
                }
                "autoconfigure" => self.entry().autoconfigure = parse_bool(value),
                "tags" => {
                    self.entry().tags_range = Some(off..line_end);
                    for (o, piece) in split_top(strip_brackets(value)) {
                        let piece_abs =
                            abs + (value.len() - strip_brackets(value).len()).min(1) + o;
                        let mut tag = ServiceTag {
                            range: off..line_end,
                            ..Default::default()
                        };
                        let p = piece.trim_start();
                        let p_abs = piece_abs + (piece.len() - p.len());
                        let idx = self.entry().tags.len();
                        self.entry().tags.push(std::mem::take(&mut tag));
                        self.tag_item(p_abs, p, idx);
                    }
                    return;
                }
                _ => {}
            }
            self.pair(&name, abs, value, false);
            return;
        }
        if let Some(dashed) = body.strip_prefix('-') {
            let after = dashed.trim_start();
            let abs = bs + body.len() - after.len();
            match self.list.as_ref().map(|(k, _)| k.as_str()) {
                Some("tags") => {
                    if *self.tag_item_indent.get_or_insert(ind) == ind {
                        self.entry().tags.push(ServiceTag {
                            range: off..line_end,
                            ..Default::default()
                        });
                        let idx = self.entry().tags.len() - 1;
                        self.tag_item(abs, after, idx);
                    }
                }
                Some("exclude") => self.scalars(ServiceItemKind::ExcludePath, abs, after),
                Some("resource") => self.scalars(ServiceItemKind::ResourcePath, abs, after),
                _ => {}
            }
        } else if in_tags && !self.entry().tags.is_empty() {
            let idx = self.entry().tags.len() - 1;
            if let Some((k, v)) = split_key(body) {
                let name = body[k].to_string();
                let value = body[v..].trim_start();
                let abs = bs + body.len() - value.len();
                self.tag_pair(idx, &name, abs, value);
            }
        }
    }

    /// Fills tag `idx` from an item: flow map, `key: value` or a bare name.
    fn tag_item(&mut self, abs: usize, s: &str, idx: usize) {
        if s.starts_with('{') {
            for (o, piece) in split_top(strip_braces(s)) {
                let p = piece.trim_start();
                let p_abs = abs + 1 + o + (piece.len() - p.len());
                if let Some((k, v)) = split_key(p) {
                    let value = p[v..].trim_start();
                    self.tag_pair(idx, &p[k], p_abs + p.len() - value.len(), value);
                }
            }
        } else if let Some((k, v)) = split_key(s) {
            let value = s[v..].trim_start();
            self.tag_pair(idx, &s[k], abs + s.len() - value.len(), value);
        } else if let Some((_, text)) = scalar(abs, s) {
            self.tag_pair(idx, "name", abs, s.trim());
            let _ = text;
        }
    }

    fn tag_pair(&mut self, idx: usize, name: &str, abs: usize, value: &str) {
        let text = scalar(abs, value).map_or(String::new(), |(_, t)| t);
        if let Some(t) = self.cur.as_mut().and_then(|e| e.tags.get_mut(idx)) {
            if name == "name" {
                t.name = text.clone();
            }
            t.props.push((name.to_string(), text));
        }
        if name == "method" {
            self.scalars(ServiceItemKind::TagMethod, abs, value);
        }
    }

    /// Handles entry-level `key: value` (not a tag).
    fn pair(&mut self, name: &str, abs: usize, value: &str, _tag: bool) {
        match name {
            "resource" => self.scalars(ServiceItemKind::ResourcePath, abs, value),
            "exclude" => self.scalars(ServiceItemKind::ExcludePath, abs, value),
            "class" => {
                if let Some((_, t)) = scalar(abs, value)
                    && let Some(e) = self.cur.as_mut()
                {
                    e.class = Some(t);
                }
                self.scalars(ServiceItemKind::ClassValue, abs, value);
            }
            "alias" => {
                let (v, a) = match value.strip_prefix('@') {
                    Some(r) => (r, abs + 1),
                    None => (value, abs),
                };
                self.scalars(ServiceItemKind::AliasTarget, a, v);
            }
            _ => {}
        }
    }

    fn flow_map(&mut self, abs: usize, s: &str, _tag: bool) {
        for (o, piece) in split_top(strip_braces(s)) {
            let p = piece.trim_start();
            let p_abs = abs + 1 + o + (piece.len() - p.len());
            if let Some((k, v)) = split_key(p) {
                let value = p[v..].trim_start();
                let name = p[k].to_string();
                self.pair(&name, p_abs + p.len() - value.len(), value, false);
            }
        }
    }

    /// Emits one item per scalar of `s` (a scalar or a one-line flow list).
    fn scalars(&mut self, kind: ServiceItemKind, abs: usize, s: &str) {
        let list = s.starts_with('[');
        let inner = if list { strip_brackets(s) } else { s };
        let base = if list { abs + 1 } else { abs };
        let pieces = if list {
            split_top(inner)
        } else {
            vec![(0, inner)]
        };
        for (o, piece) in pieces {
            let p = piece.trim_start();
            if let Some((range, text)) = scalar(base + o + (piece.len() - p.len()), p) {
                self.scan.items.push(ServiceItem { kind, range, text });
            }
        }
    }
}

fn parse_bool(v: &str) -> Option<bool> {
    match v.trim().trim_matches(['\'', '"']) {
        "true" => Some(true),
        "false" => Some(false),
        _ => None,
    }
}

fn strip_brackets(s: &str) -> &str {
    let s = s.strip_prefix('[').unwrap_or(s);
    s.strip_suffix(']').unwrap_or(s)
}

fn strip_braces(s: &str) -> &str {
    let s = s.strip_prefix('{').unwrap_or(s);
    s.strip_suffix('}').unwrap_or(s)
}

/// Byte offset of a `#` that starts a comment (outside quotes, at line start or after a space).
fn comment_start(s: &str) -> usize {
    let b = s.as_bytes();
    let mut quote: Option<u8> = None;
    for (i, &c) in b.iter().enumerate() {
        match quote {
            Some(q) => {
                if c == q {
                    quote = None;
                }
            }
            None => {
                let at_start =
                    i == 0 || matches!(b[i - 1], b' ' | b'[' | b'{' | b',' | b':' | b'-');
                if (c == b'\'' || c == b'"') && at_start {
                    quote = Some(c);
                } else if c == b'#' && (i == 0 || b[i - 1] == b' ') {
                    return i;
                }
            }
        }
    }
    b.len()
}

/// Splits `key: value`. Returns the key range (quotes excluded) and the offset after the colon.
/// A plain key ends at the first `:` followed by a space or the end.
fn split_key(s: &str) -> Option<(Range<usize>, usize)> {
    let b = s.as_bytes();
    let lead = b.iter().take_while(|c| c.is_ascii_whitespace()).count();
    let first = *b.get(lead)?;
    if matches!(first, b'-' | b'[' | b'{' | b'#' | b'&' | b'*') {
        return None;
    }
    if first == b'\'' || first == b'"' {
        let close = lead + 1 + b[lead + 1..].iter().position(|&c| c == first)?;
        let colon = close + 1 + b[close + 1..].iter().take_while(|&&c| c == b' ').count();
        return (b.get(colon) == Some(&b':')).then_some((lead + 1..close, colon + 1));
    }
    let colon =
        (lead..b.len()).find(|&i| b[i] == b':' && b.get(i + 1).is_none_or(|&n| n == b' '))?;
    let end = lead + s[lead..colon].trim_end().len();
    (end > lead).then_some((lead..end, colon + 1))
}

/// Splits `s` at top-level commas (outside quotes and nested brackets). Returns `(offset, piece)`.
fn split_top(s: &str) -> Vec<(usize, &str)> {
    let b = s.as_bytes();
    let mut out = Vec::new();
    let (mut depth, mut start) = (0i32, 0);
    let mut quote: Option<u8> = None;
    for (i, &c) in b.iter().enumerate() {
        match (quote, c) {
            (Some(q), c) if c == q => quote = None,
            (Some(_), _) => {}
            (None, b'\'' | b'"') => quote = Some(c),
            (None, b'[' | b'{') => depth += 1,
            (None, b']' | b'}') => depth -= 1,
            (None, b',') if depth == 0 => {
                out.push((start, &s[start..i]));
                start = i + 1;
            }
            _ => {}
        }
    }
    if start < s.len() {
        out.push((start, &s[start..]));
    }
    out
}

/// Reads one scalar at the start of `s` (already left-trimmed). Quotes are excluded from the range.
fn scalar(abs: usize, s: &str) -> Option<(Range<usize>, String)> {
    let b = s.as_bytes();
    let first = *b.first()?;
    let (from, to) = if first == b'\'' || first == b'"' {
        let mut i = 1;
        while i < b.len() {
            if b[i] == first {
                if first == b'\'' && b.get(i + 1) == Some(&b'\'') {
                    i += 2;
                    continue;
                }
                break;
            }
            i += if first == b'"' && b[i] == b'\\' { 2 } else { 1 };
        }
        (1, i.min(b.len()))
    } else {
        (0, s.trim_end().len())
    };
    (from < to).then(|| (abs + from..abs + to, s[from..to].to_string()))
}

/// Finds `@id` / `@?id` service references at scalar starts and appends them as items.
fn scan_refs(items: &mut Vec<ServiceItem>, abs: usize, body: &str) {
    let b = body.as_bytes();
    let mut i = 0;
    while i < b.len() {
        if b[i] == b'@' && (i == 0 || matches!(b[i - 1], b'\'' | b'"' | b' ' | b'[' | b',' | b'{'))
        {
            if b.get(i + 1) == Some(&b'@') {
                i += 2;
                continue;
            }
            let start = i + 1 + usize::from(b.get(i + 1) == Some(&b'?'));
            let len = b[start.min(b.len())..]
                .iter()
                .take_while(|&&c| {
                    !matches!(c, b'\'' | b'"' | b',' | b']' | b'}') && !c.is_ascii_whitespace()
                })
                .count();
            if len > 0 {
                items.push(ServiceItem {
                    kind: ServiceItemKind::ServiceRef,
                    range: abs + start..abs + start + len,
                    text: body[start..start + len].to_string(),
                });
            }
            i = start + len.max(1);
        } else {
            i += 1;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use ServiceItemKind::*;

    const YAML: &str = "\
# comment
services:
  _defaults:
    autowire: true
    autoconfigure: true
    public: false

  Acme\\Ext\\:
    resource: '../Classes/*'
    exclude:
      - '../Classes/Domain/Model/*'
      - \"../Classes/Dto/*\"

  Acme\\Ext\\Service\\Foo:
    arguments:
      - '@Acme\\Ext\\Service\\Bar'
      - '@?optional.service'
    class: Acme\\Ext\\Service\\FooImpl
    tags:
      - name: event.listener
        method: handle
        identifier: 'x'
  Acme\\Ext\\Service\\Alias:
    alias: Acme\\Ext\\Service\\Foo
  short.alias: '@Acme\\Ext\\Service\\Foo'
  Acme\\Ext\\Flow:
    exclude: ['../a/*', '../b/*']
    tags: [{ name: console.command, command: 'a:b' }]
parameters:
  x: '@notservice'
";

    fn of(scan: &ServicesScan, k: ServiceItemKind) -> Vec<String> {
        scan.items
            .iter()
            .filter(|i| i.kind == k)
            .map(|i| i.text.clone())
            .collect()
    }

    #[test]
    fn sv1_ids_and_blocks() {
        let s = scan_services(YAML);
        assert_eq!(of(&s, ResourceBlock), vec!["Acme\\Ext\\"]);
        assert_eq!(
            of(&s, ServiceId),
            vec![
                "Acme\\Ext\\Service\\Foo",
                "Acme\\Ext\\Service\\Alias",
                "short.alias",
                "Acme\\Ext\\Flow"
            ]
        );
    }

    #[test]
    fn sv1_paths_class_method_alias() {
        let s = scan_services(YAML);
        assert_eq!(of(&s, ResourcePath), vec!["../Classes/*"]);
        assert_eq!(
            of(&s, ExcludePath),
            vec![
                "../Classes/Domain/Model/*",
                "../Classes/Dto/*",
                "../a/*",
                "../b/*"
            ]
        );
        assert_eq!(of(&s, ClassValue), vec!["Acme\\Ext\\Service\\FooImpl"]);
        assert_eq!(of(&s, TagMethod), vec!["handle"]);
        assert_eq!(of(&s, AliasTarget), vec!["Acme\\Ext\\Service\\Foo"]);
    }

    #[test]
    fn sv1_service_refs() {
        let s = scan_services(YAML);
        assert_eq!(
            of(&s, ServiceRef),
            vec![
                "Acme\\Ext\\Service\\Bar",
                "optional.service",
                "Acme\\Ext\\Service\\Foo"
            ]
        );
    }

    #[test]
    fn sv1_ranges_match_text() {
        let s = scan_services(YAML);
        assert!(!s.items.is_empty());
        for i in &s.items {
            assert_eq!(&YAML[i.range.clone()], i.text, "{:?}", i.kind);
        }
    }

    #[test]
    fn sv1_ranges_with_crlf_and_unicode() {
        let t = "services:\r\n  # é\r\n  A\\B:\r\n    class: 'X\\Y'\r\n";
        let s = scan_services(t);
        assert_eq!(of(&s, ClassValue), vec!["X\\Y"]);
        for i in &s.items {
            assert_eq!(&t[i.range.clone()], i.text);
        }
    }

    #[test]
    fn sv1_entries_and_defaults() {
        let s = scan_services(YAML);
        assert!(s.defaults_autoconfigure);
        assert_eq!(s.entries.len(), 5);
        let foo = &s.entries[1];
        assert_eq!(foo.id, "Acme\\Ext\\Service\\Foo");
        assert_eq!(foo.class.as_deref(), Some("Acme\\Ext\\Service\\FooImpl"));
        assert_eq!(foo.tags.len(), 1);
        assert_eq!(foo.tags[0].name, "event.listener");
        assert_eq!(foo.key_count, 3);
        assert!(s.entries[0].is_resource_block);
        let flow = &s.entries[4];
        assert_eq!(flow.tags[0].name, "console.command");
        assert_eq!(
            flow.tags[0].props[1],
            ("command".to_string(), "a:b".to_string())
        );
    }

    #[test]
    fn sv1_no_services_and_garbage() {
        assert_eq!(scan_services(""), ServicesScan::default());
        assert!(scan_services("parameters:\n  a: b\n").items.is_empty());
        let _ = scan_services("services:\n\t- [[[{{{\n  : :\n  'unterminated: x\n");
    }
}
