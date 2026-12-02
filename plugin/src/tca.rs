//! TC-1, TC-2, TC-3: completion, navigation and diagnostics in TCA files.

use std::ops::Range as Bytes;

use openidea_plugin::diagnostics::Document;
use openidea_plugin::host;
use openidea_plugin::providers::{CompletionItem, CompletionKind};
use openidea_plugin::{Diagnostic, Location, Position, Range, Severity, text};

/// Role of a string literal inside an array literal.
#[derive(Clone, Debug, PartialEq, Eq)]
enum Role {
    Key,
    /// Value of the given key (the list index for list entries).
    Value(String),
}

/// A string literal with the key path of the array that holds it.
#[derive(Clone, Debug)]
struct Str {
    /// Content range, without quotes.
    range: Bytes<usize>,
    text: String,
    path: Vec<String>,
    role: Role,
    /// Not closed before the end of the scanned text.
    open: bool,
}

/// Where the end of the scanned text sits.
#[derive(Clone, Debug, PartialEq, Eq)]
struct Cursor {
    path: Vec<String>,
    /// `Some` in a value position.
    key: Option<String>,
}

struct Scan {
    strs: Vec<Str>,
    cursor: Option<Cursor>,
    /// A file-level `return [...]` was read (a complete definition, not statements on `$GLOBALS`).
    returned: bool,
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    /// File level: statements such as `$GLOBALS['TCA']['t']['columns'] = [...]`.
    Root,
    /// `[...]` or `array(...)`.
    Array,
    /// Call arguments and `{...}` blocks: never read.
    Call,
    /// `[...]` subscript after a variable.
    Sub,
}

struct Frame {
    kind: Kind,
    /// Key of the element being read, once its `=>` was seen.
    key: Option<String>,
    arrow: bool,
    idx: usize,
    /// String read at the start of an element, waiting for `=>` or `,`.
    pending: Option<(Bytes<usize>, String)>,
    /// Root only: subscripts of the current statement, and whether `=` followed them.
    prefix: Vec<String>,
    assign: bool,
}

impl Frame {
    fn new(kind: Kind) -> Frame {
        Frame {
            kind,
            key: None,
            arrow: false,
            idx: 0,
            pending: None,
            prefix: Vec::new(),
            assign: false,
        }
    }

    fn segment(&self) -> String {
        match (&self.key, self.arrow, self.kind) {
            (_, _, Kind::Call) => "()".to_string(),
            (Some(k), true, _) => k.clone(),
            _ => self.idx.to_string(),
        }
    }
}

/// Subscripts of a statement without the leading `['TCA'][table]`, so a base file and an override
/// give the same key paths.
fn normalized(prefix: &[String]) -> Vec<String> {
    match prefix.first() {
        Some(first) if first == "TCA" => prefix.iter().skip(2).cloned().collect(),
        _ => prefix.to_vec(),
    }
}

/// Key path of the array on top of `frames` (the top frame is not part of it).
fn path_of(frames: &[Frame]) -> Vec<String> {
    let mut path = normalized(&frames[0].prefix);
    let end = frames.len().saturating_sub(1);
    path.extend(frames.iter().take(end).skip(1).map(Frame::segment));
    path
}

/// Records the element read so far as a list value, when the element has no `=>`.
fn finish_list_value(frames: &mut [Frame], strs: &mut Vec<Str>) {
    let path = path_of(frames);
    let Some(top) = frames.last_mut() else {
        return;
    };
    if top.kind != Kind::Array {
        return;
    }
    if let Some((range, text)) = top.pending.take() {
        strs.push(Str {
            range,
            text,
            path,
            role: Role::Value(top.idx.to_string()),
            open: false,
        });
    }
}

/// Reads PHP array literals in `src`: every string literal with its key path and role, and
/// where the end of `src` sits. Tolerant: unbalanced input only gives partial results.
///
/// `shortcut:` no PHP parser. Heredocs, concatenations (`'a' . 'b'`), constants as keys and
/// non-literal subscripts are not understood; their strings are skipped or read as plain
/// literals. Upgrade to a real PHP parser if a real file needs one.
fn scan(src: &str) -> Scan {
    let b = src.as_bytes();
    let mut frames = vec![Frame::new(Kind::Root)];
    let mut strs: Vec<Str> = Vec::new();
    let mut last_ident = String::new();
    let mut prev_sub = false;
    let mut returned = false;
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        if c == b'#' && b.get(i + 1) != Some(&b'[') || c == b'/' && b.get(i + 1) == Some(&b'/') {
            i = src[i..].find('\n').map_or(b.len(), |n| i + n);
            continue;
        }
        if c == b'/' && b.get(i + 1) == Some(&b'*') {
            i = src[i + 2..].find("*/").map_or(b.len(), |n| i + 2 + n + 2);
            continue;
        }
        let after_var = std::mem::take(&mut prev_sub);
        match c {
            b'\'' | b'"' => {
                let start = i + 1;
                let mut j = start;
                while j < b.len() && b[j] != c {
                    j += if b[j] == b'\\' { 2 } else { 1 };
                }
                let end = j.min(b.len());
                let open = j >= b.len();
                i = if open { end } else { end + 1 };
                let text = src[start..end].to_string();
                let path = path_of(&frames);
                let top = frames.last_mut().expect("root frame");
                match top.kind {
                    Kind::Array if top.arrow => strs.push(Str {
                        range: start..end,
                        text,
                        path,
                        role: Role::Value(top.key.clone().unwrap_or_default()),
                        open,
                    }),
                    Kind::Array if open => strs.push(Str {
                        range: start..end,
                        text,
                        path,
                        role: Role::Key,
                        open,
                    }),
                    Kind::Array | Kind::Sub => top.pending = Some((start..end, text)),
                    Kind::Root if top.assign => {
                        let mut np = normalized(&top.prefix);
                        strs.push(Str {
                            range: start..end,
                            text,
                            role: Role::Value(np.pop().unwrap_or_default()),
                            path: np,
                            open,
                        });
                    }
                    _ => {}
                }
                last_ident.clear();
            }
            b'=' => {
                let next = b.get(i + 1);
                let top = frames.last_mut().expect("root frame");
                if next == Some(&b'>') {
                    i += 2;
                    if top.kind == Kind::Array {
                        let key = match top.pending.take() {
                            Some((range, text)) => {
                                let key = text.clone();
                                let path = path_of(&frames);
                                strs.push(Str {
                                    range,
                                    text,
                                    path,
                                    role: Role::Key,
                                    open: false,
                                });
                                key
                            }
                            None => last_ident.clone(),
                        };
                        let top = frames.last_mut().expect("root frame");
                        top.key = Some(key);
                        top.arrow = true;
                    }
                } else if next == Some(&b'=') {
                    i += 2;
                } else {
                    i += 1;
                    if top.kind == Kind::Root && !top.prefix.is_empty() {
                        top.assign = true;
                    }
                }
                last_ident.clear();
            }
            b',' => {
                i += 1;
                finish_list_value(&mut frames, &mut strs);
                let top = frames.last_mut().expect("root frame");
                if top.kind == Kind::Array {
                    top.arrow = false;
                    top.key = None;
                    top.idx += 1;
                }
                last_ident.clear();
            }
            b';' => {
                i += 1;
                let top = frames.last_mut().expect("root frame");
                if top.kind == Kind::Root {
                    top.prefix.clear();
                    top.assign = false;
                }
                last_ident.clear();
            }
            b'[' | b'(' | b'{' => {
                i += 1;
                let top = frames.last().expect("root frame");
                let kind = match c {
                    b'[' if top.kind == Kind::Root && after_var => Kind::Sub,
                    b'[' => Kind::Array,
                    b'(' if last_ident.eq_ignore_ascii_case("array") => Kind::Array,
                    _ => Kind::Call,
                };
                returned |= kind == Kind::Array && top.kind == Kind::Root && last_ident == "return";
                frames.push(Frame::new(kind));
                last_ident.clear();
            }
            b']' | b')' | b'}' => {
                i += 1;
                finish_list_value(&mut frames, &mut strs);
                if frames.len() > 1 {
                    let done = frames.pop().expect("checked length");
                    if done.kind == Kind::Sub {
                        let root = &mut frames[0];
                        root.prefix
                            .push(done.pending.map(|(_, t)| t).unwrap_or_default());
                        prev_sub = true;
                    }
                }
                last_ident.clear();
            }
            b'$' | b'_' | b'\\' | b'a'..=b'z' | b'A'..=b'Z' | b'0'..=b'9' => {
                let start = i;
                i += 1;
                while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_' || b[i] == b'\\')
                {
                    i += 1;
                }
                prev_sub = c == b'$';
                last_ident = src[start..i].trim_start_matches('$').to_string();
            }
            _ => {
                i += 1;
                last_ident.clear();
            }
        }
    }
    let top = frames.last().expect("root frame");
    let cursor = match top.kind {
        Kind::Array => Some(Cursor {
            path: path_of(&frames),
            key: top.arrow.then(|| top.key.clone().unwrap_or_default()),
        }),
        Kind::Root if top.assign => {
            let mut np = normalized(&top.prefix);
            np.pop().map(|key| Cursor {
                path: np,
                key: Some(key),
            })
        }
        _ => None,
    };
    Scan {
        strs,
        cursor,
        returned,
    }
}

/// True for a PHP document under `Configuration/TCA/` (base files and `Overrides/`).
fn is_tca(doc: &Document) -> bool {
    doc.language == "php" && doc.path.ends_with(".php") && doc.path.contains("/Configuration/TCA/")
}

fn is_override(doc: &Document) -> bool {
    doc.path.contains("/Configuration/TCA/Overrides/")
}

// ---- built-in knowledge ----
//
// shortcut: these tables are written by hand from TYPO3 TCA reference knowledge and are NOT
// generated from the reference. Verify them against the TYPO3 v13/v14 TCA reference before release.

const ROOT_KEYS: &[&str] = &["ctrl", "columns", "types", "palettes", "interface"];

const CTRL_KEYS: &[&str] = &[
    "title",
    "label",
    "label_alt",
    "sortby",
    "default_sortby",
    "delete",
    "enablecolumns",
    "searchFields",
    "iconfile",
    "languageField",
    "transOrigPointerField",
    "transOrigDiffSourceField",
    "translationSource",
    "hideTable",
    "rootLevel",
    "security",
];

const COLUMN_KEYS: &[&str] = &[
    "label",
    "description",
    "config",
    "exclude",
    "displayCond",
    "onChange",
];

const TYPE_KEYS: &[&str] = &["showitem", "columnsOverrides"];

const FIELD_TYPES: &[&str] = &[
    "input",
    "text",
    "select",
    "check",
    "radio",
    "group",
    "passthrough",
    "none",
    "language",
    "folder",
    "json",
    "category",
    "email",
    "datetime",
    "color",
    "number",
    "link",
    "slug",
    "file",
    "inline",
    "imageManipulation",
    "flex",
    "uuid",
    "user",
];

/// Options of `config` by `type` (`type` itself is added for all).
const CONFIG_KEYS: &[(&str, &[&str])] = &[
    (
        "input",
        &[
            "size",
            "max",
            "min",
            "eval",
            "default",
            "placeholder",
            "required",
            "readOnly",
            "nullable",
            "mode",
            "valuePicker",
            "autocomplete",
            "is_in",
            "renderType",
        ],
    ),
    (
        "text",
        &[
            "cols",
            "rows",
            "max",
            "min",
            "eval",
            "default",
            "placeholder",
            "required",
            "readOnly",
            "nullable",
            "enableRichtext",
            "richtextConfiguration",
            "format",
            "wrap",
            "fixedFont",
            "renderType",
        ],
    ),
    (
        "select",
        &[
            "renderType",
            "items",
            "foreign_table",
            "foreign_table_where",
            "MM",
            "maxitems",
            "minitems",
            "size",
            "default",
            "itemsProcFunc",
            "fileFolderConfig",
            "multiple",
            "readOnly",
            "required",
            "treeConfig",
            "MM_opposite_field",
            "MM_match_fields",
            "foreign_table_prefix",
            "authMode",
        ],
    ),
    (
        "check",
        &["items", "default", "cols", "renderType", "readOnly"],
    ),
    ("radio", &["items", "default", "readOnly"]),
    (
        "group",
        &[
            "allowed",
            "size",
            "maxitems",
            "minitems",
            "MM",
            "default",
            "readOnly",
            "multiple",
            "hideSuggest",
            "suggestOptions",
            "elementBrowserEntryPoints",
            "MM_opposite_field",
        ],
    ),
    ("passthrough", &["default"]),
    ("none", &["size", "format"]),
    ("language", &["default"]),
    (
        "folder",
        &[
            "size",
            "maxitems",
            "minitems",
            "default",
            "readOnly",
            "autoSizeMax",
        ],
    ),
    (
        "json",
        &[
            "default",
            "placeholder",
            "readOnly",
            "required",
            "nullable",
            "cols",
            "rows",
            "enableCodeEditor",
        ],
    ),
    (
        "category",
        &[
            "relationship",
            "size",
            "maxitems",
            "minitems",
            "default",
            "exclusiveKeys",
            "treeConfig",
            "readOnly",
        ],
    ),
    (
        "email",
        &[
            "size",
            "default",
            "placeholder",
            "required",
            "readOnly",
            "nullable",
            "autocomplete",
            "eval",
        ],
    ),
    (
        "datetime",
        &[
            "format",
            "default",
            "nullable",
            "required",
            "readOnly",
            "dbType",
            "range",
            "disableAgeDisplay",
            "placeholder",
        ],
    ),
    (
        "color",
        &[
            "size",
            "default",
            "placeholder",
            "required",
            "readOnly",
            "nullable",
            "valuePicker",
            "opacity",
        ],
    ),
    (
        "number",
        &[
            "size",
            "format",
            "default",
            "placeholder",
            "required",
            "readOnly",
            "nullable",
            "slider",
            "range",
            "valuePicker",
        ],
    ),
    (
        "link",
        &[
            "size",
            "default",
            "placeholder",
            "required",
            "readOnly",
            "nullable",
            "allowedTypes",
            "appearance",
            "autocomplete",
            "valuePicker",
        ],
    ),
    (
        "slug",
        &[
            "generatorOptions",
            "fallbackCharacter",
            "eval",
            "prependSlash",
            "size",
            "default",
            "readOnly",
            "appearance",
        ],
    ),
    (
        "file",
        &[
            "allowed",
            "maxitems",
            "minitems",
            "appearance",
            "overrideChildTca",
            "foreign_types",
            "readOnly",
        ],
    ),
    (
        "inline",
        &[
            "foreign_table",
            "foreign_field",
            "foreign_sortby",
            "foreign_label",
            "foreign_selector",
            "foreign_unique",
            "foreign_match_fields",
            "foreign_table_field",
            "foreign_default_sortby",
            "MM",
            "maxitems",
            "minitems",
            "appearance",
            "behaviour",
            "overrideChildTca",
            "symmetric_field",
            "symmetric_label",
            "symmetric_sortby",
            "customControls",
            "filter",
            "default",
            "readOnly",
        ],
    ),
    (
        "imageManipulation",
        &[
            "cropVariants",
            "allowedExtensions",
            "file_field",
            "enableZoom",
            "readOnly",
        ],
    ),
    (
        "flex",
        &[
            "ds",
            "ds_pointerField",
            "ds_pointerField_searchParent",
            "ds_pointerField_searchParent_subField",
            "default",
            "readOnly",
        ],
    ),
    (
        "uuid",
        &[
            "version",
            "enableCopyToClipboard",
            "size",
            "required",
            "default",
            "readOnly",
        ],
    ),
    ("user", &["renderType", "parameters", "default", "readOnly"]),
];

const RENDER_TYPES: &[(&str, &[&str])] = &[
    (
        "select",
        &[
            "selectSingle",
            "selectCheckBox",
            "selectMultipleSideBySide",
            "selectSingleBox",
            "selectTree",
        ],
    ),
    (
        "check",
        &["checkboxToggle", "checkboxLabeledToggle", "check"],
    ),
    ("input", &["inputLink", "inputDateTime", "colorPicker"]),
];

const EVALS: &[&str] = &[
    "trim",
    "int",
    "double2",
    "required",
    "unique",
    "uniqueInPid",
    "lower",
    "upper",
    "nospace",
    "alphanum",
    "alphanum_x",
    "num",
    "null",
    "password",
    "date",
    "datetime",
    "time",
    "timesec",
    "year",
    "md5",
    "is_in",
    "domainname",
];

/// Items of `showitem` that are not column names.
const SPECIAL_ITEMS: &[&str] = &[
    "--div--;",
    "--palette--;;",
    "--linebreak--",
    "--passthrough--",
];

fn config_keys(config_type: Option<&str>) -> Vec<&'static str> {
    let mut out = vec!["type"];
    for (name, keys) in CONFIG_KEYS {
        if config_type.is_none_or(|t| t == *name) {
            out.extend(*keys);
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

fn render_types(config_type: Option<&str>) -> Vec<&'static str> {
    RENDER_TYPES
        .iter()
        .filter(|(name, _)| config_type.is_none_or(|t| t == *name))
        .flat_map(|(_, v)| v.iter().copied())
        .collect()
}

/// Static key names valid in the array at `path`.
fn keys_at(path: &[String], config_type: Option<&str>) -> Vec<&'static str> {
    let p: Vec<&str> = path.iter().map(String::as_str).collect();
    match p.as_slice() {
        [] => ROOT_KEYS.to_vec(),
        ["ctrl"] => CTRL_KEYS.to_vec(),
        ["columns" | "columnsOverrides", _] => COLUMN_KEYS.to_vec(),
        ["types", _] => TYPE_KEYS.to_vec(),
        ["palettes", _] => vec!["showitem"],
        [.., "config"] => config_keys(config_type),
        _ => Vec::new(),
    }
}

// ---- helpers shared by the three features ----

fn range_of(src: &str, r: &Bytes<usize>) -> openidea_plugin::Range {
    openidea_plugin::Range::new(
        openidea_plugin::text::position(src, r.start),
        openidea_plugin::text::position(src, r.end),
    )
}

/// Keys of the arrays at `path` (for example the column names at `["columns"]`).
fn keys_of<'a>(scan: &'a Scan, path: &'a [&str]) -> impl Iterator<Item = &'a Str> {
    scan.strs.iter().filter(move |s| {
        s.role == Role::Key && !s.open && s.path.iter().map(String::as_str).eq(path.iter().copied())
    })
}

/// Parts of every comma-separated `showitem` entry, each as an absolute byte range plus its
/// trimmed text (`field;label;palette` gives three parts).
fn showitem_parts<'a>(s: &Str, text: &'a str) -> Vec<Vec<(Bytes<usize>, &'a str)>> {
    fn trimmed(abs: usize, part: &str) -> (Bytes<usize>, &str) {
        let lead = part.len() - part.trim_start().len();
        let t = part.trim();
        (abs + lead..abs + lead + t.len(), t)
    }
    let mut out = Vec::new();
    let mut at = s.range.start;
    for item in text[s.range.clone()].split(',') {
        let mut parts = Vec::new();
        let mut part_at = at;
        for part in item.split(';') {
            parts.push(trimmed(part_at, part));
            part_at += part.len() + 1;
        }
        out.push(parts);
        at += item.len() + 1;
    }
    out
}

/// True for `showitem` strings of a type or palette.
fn is_showitem(s: &Str) -> bool {
    matches!(&s.role, Role::Value(k) if k == "showitem")
        && s.path.len() == 2
        && matches!(s.path[0].as_str(), "types" | "palettes")
}

/// Table names of the project: the file names in `Configuration/TCA/`, sorted.
fn project_tables(doc: &Document) -> Vec<(String, String)> {
    let Some(project) = host::project_of(&doc.path) else {
        return Vec::new();
    };
    let mut out: Vec<(String, String)> =
        crate::index::find(&project, "**/Configuration/TCA/*.php", 5000)
            .into_iter()
            .filter_map(|p| {
                let name = p.rsplit('/').next()?.strip_suffix(".php")?.to_string();
                Some((name, p))
            })
            .collect();
    out.sort();
    out.dedup_by(|a, b| a.0 == b.0);
    out
}

fn item(
    label: &str,
    kind: CompletionKind,
    insert: String,
    replace: Option<Range>,
) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        detail: None,
        kind: Some(kind),
        insert_text: insert,
        snippet: false,
        replace,
        sort_text: None,
        filter_text: None,
        documentation: None,
        additional_edits: Vec::new(),
    }
}

/// TC-1: keys by context (`ctrl`, column, `config` by `type`, type, palette) and values for
/// `type`, `renderType`, `eval`, `foreign_table` / `allowed` (project tables) and `showitem`
/// (columns and palettes of the same file). Only in TCA files.
///
/// Inside a string the item replaces what was typed of the current word (after the last `,`
/// for lists); outside a string keys insert `'key' => ` and values insert a quoted literal.
pub fn completion(doc: &Document, at: Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
    if !is_tca(doc) {
        return Vec::new();
    }
    let Some(offset) = text::offset(&doc.text, at).filter(|o| doc.text.is_char_boundary(*o)) else {
        return Vec::new();
    };
    let head = scan(&doc.text[..offset]);
    let Some(cursor) = head.cursor.clone() else {
        return Vec::new();
    };
    let open = head.strs.last().filter(|s| s.open && s.range.end == offset);
    let full = scan(&doc.text);
    let config_type = full
        .strs
        .iter()
        .find(|s| s.path == cursor.path && s.role == Role::Value("type".into()))
        .map(|s| s.text.as_str());
    let wrap = |label: &str, kind, token_len: Option<usize>, pair: bool| match token_len {
        Some(n) => item(
            label,
            kind,
            label.to_string(),
            Some(Range::new(text::position(&doc.text, offset - n), at)),
        ),
        None if pair => item(label, kind, format!("'{label}' => "), None),
        None => item(label, kind, format!("'{label}'"), None),
    };
    let Some(key) = cursor.key.as_deref() else {
        return keys_at(&cursor.path, config_type)
            .into_iter()
            .map(|k| {
                let n = open.map(|s| s.text.len());
                wrap(k, CompletionKind::Property, n, true)
            })
            .collect();
    };
    // Value position: candidates plus whether the value is a comma list.
    let path: Vec<&str> = cursor.path.iter().map(String::as_str).collect();
    let in_config = path.last() == Some(&"config");
    let (names, kind, list): (Vec<String>, CompletionKind, bool) = match key {
        "type" if in_config => (own(FIELD_TYPES), CompletionKind::EnumMember, false),
        "renderType" if in_config => (
            own(&render_types(config_type)),
            CompletionKind::EnumMember,
            false,
        ),
        "eval" => (own(EVALS), CompletionKind::EnumMember, true),
        "foreign_table" | "allowed" => (
            project_tables(doc).into_iter().map(|(n, _)| n).collect(),
            CompletionKind::Reference,
            key == "allowed",
        ),
        "showitem" if matches!(path.as_slice(), ["types" | "palettes", _]) => {
            let Some(s) = open else {
                return Vec::new();
            };
            return showitem_items(doc, &full, s, offset, at);
        }
        _ => return Vec::new(),
    };
    let token_len = open.map(|s| {
        let typed = &s.text;
        let word = if list {
            typed.rsplit(',').next().unwrap_or_default()
        } else {
            typed.as_str()
        };
        word.trim_start().len()
    });
    names
        .iter()
        .filter(|n| {
            token_len.is_none_or(|len| {
                let s = open.map_or("", |s| s.text.as_str());
                n.starts_with(&s[s.len() - len..])
            })
        })
        .map(|n| wrap(n, kind, token_len, false))
        .collect()
}

fn own(v: &[&str]) -> Vec<String> {
    v.iter().map(|s| (*s).to_string()).collect()
}

/// Items for the entry being typed inside a `showitem` string: column names and special items
/// for the field part, palette names after `--palette--;label;`.
fn showitem_items(
    doc: &Document,
    full: &Scan,
    open: &Str,
    offset: usize,
    at: Position,
) -> Vec<CompletionItem> {
    let entry = open
        .text
        .rsplit(',')
        .next()
        .unwrap_or_default()
        .trim_start();
    let parts: Vec<&str> = entry.split(';').collect();
    let token = parts.last().copied().unwrap_or_default();
    let replace = Some(Range::new(
        text::position(&doc.text, offset - token.len()),
        at,
    ));
    let (names, kind): (Vec<String>, CompletionKind) = if parts.len() == 1 {
        let mut v: Vec<String> = keys_of(full, &["columns"])
            .map(|s| s.text.clone())
            .collect();
        v.dedup();
        v.extend(own(SPECIAL_ITEMS));
        (v, CompletionKind::Field)
    } else if parts.len() == 3 && parts[0] == "--palette--" {
        (
            keys_of(full, &["palettes"])
                .map(|s| s.text.clone())
                .collect(),
            CompletionKind::Reference,
        )
    } else {
        return Vec::new();
    };
    names
        .iter()
        .filter(|n| n.starts_with(token))
        .map(|n| item(n, kind, n.clone(), replace))
        .collect()
}

/// TC-2: from a table name in `foreign_table` / `allowed` to its TCA file, from a field name in
/// `showitem` to its `columns` entry in the same file, from a palette name after `--palette--`
/// to the palette key.
pub fn definition_at(doc: &Document, at: Position) -> Vec<Location> {
    if !is_tca(doc) {
        return Vec::new();
    }
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let full = scan(&doc.text);
    let Some(s) = full
        .strs
        .iter()
        .find(|s| !s.open && s.range.start <= offset && offset <= s.range.end)
    else {
        return Vec::new();
    };
    let local = |t: &Str| Location {
        path: doc.path.clone(),
        range: range_of(&doc.text, &t.range),
    };
    match &s.role {
        Role::Value(k) if matches!(k.as_str(), "foreign_table" | "allowed") => {
            let mut at_ = s.range.start;
            for name in s.text.split(',') {
                let r = at_..at_ + name.len();
                at_ += name.len() + 1;
                if r.start <= offset && offset <= r.end {
                    return project_tables(doc)
                        .into_iter()
                        .filter(|(n, _)| n == name.trim())
                        .map(|(_, path)| Location {
                            path,
                            range: Range::default(),
                        })
                        .take(1)
                        .collect();
                }
            }
            Vec::new()
        }
        Role::Value(_) if is_showitem(s) => {
            for parts in showitem_parts(s, &doc.text) {
                for (n, (r, name)) in parts.iter().enumerate() {
                    if !(r.start <= offset && offset <= r.end) || name.is_empty() {
                        continue;
                    }
                    let target = match (n, parts[0].1) {
                        (0, f) if !f.starts_with("--") => keys_of(&full, &["columns"])
                            .find(|c| c.text == *name)
                            .map(local),
                        (2, "--palette--") => keys_of(&full, &["palettes"])
                            .find(|c| c.text == *name)
                            .map(local),
                        _ => None,
                    };
                    return target.into_iter().collect();
                }
            }
            Vec::new()
        }
        _ => Vec::new(),
    }
}

fn warn(src: &str, r: &Bytes<usize>, code: &str, message: String) -> Diagnostic {
    let mut d = Diagnostic::new(range_of(src, r), Severity::Warning, message);
    d.code = Some(code.to_string());
    d
}

/// Columns TYPO3 adds itself from `ctrl` (enable columns, language and description fields, ...):
/// they appear in `showitem` without a `columns` entry.
fn implicit_columns(scan: &Scan) -> Vec<&str> {
    const CTRL_COLUMNS: &[&str] = &[
        "languageField",
        "transOrigPointerField",
        "transOrigDiffSourceField",
        "translationSource",
        "descriptionColumn",
        "editlock",
        "type",
    ];
    // shortcut: `rowDescription` is assumed to be added by the core to every table; verify per TYPO3 version.
    let mut out = vec!["rowDescription"];
    out.extend(
        scan.strs
            .iter()
            .filter(|s| {
                matches!(&s.role, Role::Value(k)
                if (s.path == ["ctrl"] && CTRL_COLUMNS.contains(&k.as_str()))
                    || s.path == ["ctrl", "enablecolumns"])
            })
            .map(|s| s.text.as_str()),
    );
    out
}

/// TC-3: `showitem` fields that are no column of the file (`T3-TCA-UNKNOWN-FIELD`) and palettes
/// that are not defined in it (`T3-TCA-UNKNOWN-PALETTE`), as warnings. Special items (`--div--`,
/// `--palette--`, `--linebreak--`, `--passthrough--`) are never fields, and neither are the columns
/// TYPO3 derives from `ctrl`. A file under `Overrides/` is only checked when it is a complete
/// `return [...]` definition with its own `columns`: an override usually refers to columns and
/// palettes of other files, or adds columns through calls, so any check there would be a guess.
pub fn diagnostics(doc: &Document) -> Vec<Diagnostic> {
    if !is_tca(doc) {
        return Vec::new();
    }
    let full = scan(&doc.text);
    let columns: Vec<&str> = keys_of(&full, &["columns"])
        .map(|s| s.text.as_str())
        .collect();
    let palettes: Vec<&str> = keys_of(&full, &["palettes"])
        .map(|s| s.text.as_str())
        .collect();
    if is_override(doc) && !(full.returned && !columns.is_empty()) {
        return Vec::new();
    }
    let implicit = implicit_columns(&full);
    let mut out = Vec::new();
    for s in full.strs.iter().filter(|s| !s.open && is_showitem(s)) {
        for parts in showitem_parts(s, &doc.text) {
            let (field_range, field) = &parts[0];
            if field.is_empty() {
                continue;
            }
            if !field.starts_with("--") {
                if !columns.contains(field) && !implicit.contains(field) {
                    let message = match field.split_once(char::is_whitespace) {
                        Some((a, b)) => {
                            format!("Missing comma between `{a}` and `{}`", b.trim_start())
                        }
                        None => format!("`{field}` is not a column of this file"),
                    };
                    out.push(warn(
                        &doc.text,
                        field_range,
                        "T3-TCA-UNKNOWN-FIELD",
                        message,
                    ));
                }
            } else if *field == "--palette--"
                && let Some((r, name)) = parts.get(2)
                && !name.is_empty()
                && !palettes.contains(name)
            {
                out.push(warn(
                    &doc.text,
                    r,
                    "T3-TCA-UNKNOWN-PALETTE",
                    format!("Palette `{name}` is not defined in this file"),
                ));
            }
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    const PATH: &str = "/p/packages/e/Configuration/TCA/tx_e_thing.php";

    const TABLE: &str = "<?php\nreturn [\n    'ctrl' => [\n        'title' => 'Thing',\n        'label' => 'title',\n    ],\n    'columns' => [\n        'title' => [\n            'label' => 'Title',\n            'config' => [\n                'type' => 'input',\n                'size' => 30,\n            ],\n        ],\n        'body' => ['config' => ['type' => 'text']],\n    ],\n    'types' => [\n        '0' => ['showitem' => 'title, --palette--;;main, body'],\n    ],\n    'palettes' => [\n        'main' => ['showitem' => 'title'],\n    ],\n];\n";

    fn setup() -> MockHost {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/e/Configuration/TCA/tx_e_other.php", "<?php");
        mock.add_file("/p/packages/e/Configuration/TCA/pages.php", "<?php");
        mock.add_file(
            "/p/packages/e/Configuration/TCA/Overrides/tt_content.php",
            "<?php",
        );
        mock
    }

    fn doc_at(path: &str, language: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: language.into(),
            version: 1,
            text: text.into(),
        }
    }

    fn doc(text: &str) -> Document {
        doc_at(PATH, "php", text)
    }

    /// Document from text holding one `|` caret marker, and the caret position.
    fn caret(marked: &str) -> (Document, Position) {
        let i = marked.find('|').unwrap();
        let clean = marked.replacen('|', "", 1);
        let pos = text::position(&clean, i);
        (doc(&clean), pos)
    }

    fn complete(marked: &str) -> Vec<CompletionItem> {
        let (d, p) = caret(marked);
        completion(&d, p, None)
    }

    fn labels(items: &[CompletionItem]) -> Vec<&str> {
        items.iter().map(|i| i.label.as_str()).collect()
    }

    fn cursor_of(src: &str) -> Cursor {
        scan(src).cursor.expect("cursor")
    }

    fn p(parts: &[&str]) -> Vec<String> {
        parts.iter().map(|s| s.to_string()).collect()
    }

    // ---- scanner ----

    #[test]
    fn scanner_gives_key_path_in_key_position() {
        let c = cursor_of("<?php return ['columns' => ['title' => ['config' => [ '");
        assert_eq!(c.path, p(&["columns", "title", "config"]));
        assert_eq!(c.key, None);
    }

    #[test]
    fn scanner_gives_value_position_after_arrow() {
        let c = cursor_of("<?php return ['columns' => ['t' => ['config' => ['type' => '");
        assert_eq!(c.path, p(&["columns", "t", "config"]));
        assert_eq!(c.key.as_deref(), Some("type"));
    }

    #[test]
    fn scanner_ignores_strings_comments_and_calls() {
        let src = "<?php return ['a' => [ // ['x' => [\n /* ['y' => [ */ 'b[' => foo(['n' => 1], 2), 'c' => [ '";
        let c = cursor_of(src);
        assert_eq!(c.path, p(&["a", "c"]));
        assert_eq!(c.key, None);
    }

    #[test]
    fn scanner_follows_global_assignments() {
        let c = cursor_of("<?php $GLOBALS['TCA']['tt_content']['columns']['x']['config'] = [ '");
        assert_eq!(c.path, p(&["columns", "x", "config"]));
        assert_eq!(c.key, None);
        let c =
            cursor_of("<?php $GLOBALS['TCA']['tt_content']['columns']['x']['config']['type'] = '");
        assert_eq!(c.path, p(&["columns", "x", "config"]));
        assert_eq!(c.key.as_deref(), Some("type"));
    }

    #[test]
    fn scanner_handles_array_call_syntax() {
        let c = cursor_of("<?php return array('ctrl' => array( '");
        assert_eq!(c.path, p(&["ctrl"]));
    }

    #[test]
    fn scanner_never_panics_on_truncation_or_mutation() {
        let src =
            format!("{TABLE}$GLOBALS['TCA']['x']['y'] = ['é' => \"a\\\"b\", 3 => [/* c */]];\n");
        for end in 0..=src.len() {
            if src.is_char_boundary(end) {
                let _ = scan(&src[..end]);
            }
        }
        let junk = [
            "'", "\"", "[", "]", "(", ")", "=>", "/*", "#", "\\", "é", "$", ",",
        ];
        for at in 0..src.len() {
            if !src.is_char_boundary(at) {
                continue;
            }
            for j in junk {
                let mut s = src.clone();
                s.insert_str(at, j);
                let _ = scan(&s);
                let d = doc(&s);
                let _ = diagnostics(&d);
                let _ = completion(&d, text::position(&s, at), None);
                let _ = definition_at(&d, text::position(&s, at));
            }
        }
    }

    // ---- TC-1 ----

    #[test]
    fn tc1_ctrl_keys() {
        let _m = setup();
        let got = complete("<?php return ['ctrl' => ['|");
        for k in [
            "title",
            "label",
            "sortby",
            "enablecolumns",
            "searchFields",
            "security",
        ] {
            assert!(labels(&got).contains(&k), "{k} in {:?}", labels(&got));
        }
        let (d, _) = caret("<?php return ['ctrl' => ['|");
        assert_eq!(
            got[0].replace.unwrap().start,
            text::position(&d.text, d.text.len())
        );
    }

    #[test]
    fn tc1_column_keys() {
        let _m = setup();
        let got = complete("<?php return ['columns' => ['title' => ['|");
        assert_eq!(
            labels(&got),
            [
                "label",
                "description",
                "config",
                "exclude",
                "displayCond",
                "onChange"
            ]
        );
    }

    #[test]
    fn tc1_config_keys_depend_on_type() {
        let _m = setup();
        let sel =
            complete("<?php return ['columns' => ['t' => ['config' => ['type' => 'select', '|");
        assert!(labels(&sel).contains(&"foreign_table"));
        assert!(labels(&sel).contains(&"renderType"));
        let inp =
            complete("<?php return ['columns' => ['t' => ['config' => ['type' => 'input', '|");
        assert!(labels(&inp).contains(&"eval"));
        assert!(!labels(&inp).contains(&"foreign_table"));
    }

    #[test]
    fn tc1_key_outside_a_string_inserts_quoted_pair() {
        let _m = setup();
        let got = complete("<?php return ['ctrl' => [\n    |\n]];");
        let title = got.iter().find(|i| i.label == "title").unwrap();
        assert_eq!(title.insert_text, "'title' => ");
    }

    #[test]
    fn tc1_type_values() {
        let _m = setup();
        let got = complete("<?php return ['columns' => ['t' => ['config' => ['type' => '|");
        for k in ["input", "select", "group", "passthrough", "inline", "uuid"] {
            assert!(labels(&got).contains(&k), "{k}");
        }
    }

    #[test]
    fn tc1_render_types_follow_type() {
        let _m = setup();
        let got = complete(
            "<?php return ['columns' => ['t' => ['config' => ['type' => 'select', 'renderType' => '|",
        );
        assert!(labels(&got).contains(&"selectSingle"));
        assert!(labels(&got).contains(&"selectTree"));
        assert!(!labels(&got).contains(&"inputLink"));
        let got = complete(
            "<?php return ['columns' => ['t' => ['config' => ['type' => 'input', 'renderType' => '|",
        );
        assert!(labels(&got).contains(&"inputLink"));
    }

    #[test]
    fn tc1_eval_completes_the_last_list_entry() {
        let _m = setup();
        let (d, pos) = caret(
            "<?php return ['columns' => ['t' => ['config' => ['type' => 'input', 'eval' => 'trim, un|",
        );
        let got = completion(&d, pos, None);
        assert!(labels(&got).contains(&"unique"));
        assert!(labels(&got).contains(&"uniqueInPid"));
        let start = got[0].replace.unwrap().start;
        assert_eq!(start.character, pos.character - 2);
    }

    #[test]
    fn tc1_foreign_table_and_allowed_offer_project_tables() {
        let _m = setup();
        let got = complete(
            "<?php return ['columns' => ['t' => ['config' => ['type' => 'select', 'foreign_table' => '|",
        );
        assert!(labels(&got).contains(&"tx_e_other"));
        assert!(labels(&got).contains(&"pages"));
        assert!(
            !labels(&got).contains(&"tt_content"),
            "overrides are not tables"
        );
        let got = complete(
            "<?php return ['columns' => ['t' => ['config' => ['type' => 'group', 'allowed' => 'pages,tx_|",
        );
        assert_eq!(labels(&got), ["tx_e_other"]);
    }

    #[test]
    fn tc1_showitem_offers_columns_of_the_file_and_palettes() {
        let _m = setup();
        let src = TABLE.replace("'title, --palette--;;main, body'", "'title, |'");
        let got = complete(&src);
        assert!(labels(&got).contains(&"title"));
        assert!(labels(&got).contains(&"body"));
        assert!(labels(&got).contains(&"--div--;"));
        let src = TABLE.replace(
            "'title, --palette--;;main, body'",
            "'title, --palette--;;|'",
        );
        assert_eq!(labels(&complete(&src)), ["main"]);
    }

    #[test]
    fn tc1_other_files_get_nothing() {
        let _m = setup();
        let d = doc_at("/p/a.php", "php", "<?php return ['ctrl' => ['");
        let at = text::position(&d.text, d.text.len());
        assert!(completion(&d, at, None).is_empty());
        let d = doc_at(PATH, "html", "<?php return ['ctrl' => ['");
        assert!(completion(&d, at, None).is_empty());
    }

    // ---- TC-2 ----

    fn at_in(d: &Document, needle: &str, n: usize) -> Position {
        text::position(&d.text, d.text.find(needle).unwrap() + n)
    }

    #[test]
    fn tc2_table_name_goes_to_its_tca_file() {
        let _m = setup();
        let d = doc(&TABLE.replace(
            "'type' => 'input'",
            "'type' => 'select', 'foreign_table' => 'tx_e_other'",
        ));
        let got = definition_at(&d, at_in(&d, "tx_e_other", 3));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            got[0].path,
            "/p/packages/e/Configuration/TCA/tx_e_other.php"
        );
    }

    #[test]
    fn tc2_allowed_list_resolves_the_entry_under_the_cursor() {
        let _m = setup();
        let d = doc(&TABLE.replace(
            "'type' => 'input'",
            "'type' => 'group', 'allowed' => 'pages,tx_e_other'",
        ));
        let got = definition_at(&d, at_in(&d, "tx_e_other", 2));
        assert_eq!(
            got[0].path,
            "/p/packages/e/Configuration/TCA/tx_e_other.php"
        );
        let got = definition_at(&d, at_in(&d, "pages,", 2));
        assert_eq!(got[0].path, "/p/packages/e/Configuration/TCA/pages.php");
    }

    #[test]
    fn tc2_showitem_field_goes_to_its_column() {
        let _m = setup();
        let d = doc(TABLE);
        let got = definition_at(&d, at_in(&d, "title, --", 2));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, PATH);
        let start = text::offset(&d.text, got[0].range.start).unwrap();
        assert_eq!(&d.text[start..start + 5], "title");
        assert!(d.text[..start].ends_with("'columns' => [\n        '"));
    }

    #[test]
    fn tc2_palette_goes_to_the_palette_key() {
        let _m = setup();
        let d = doc(TABLE);
        let got = definition_at(&d, at_in(&d, ";;main", 4));
        assert_eq!(got.len(), 1, "{got:?}");
        let start = text::offset(&d.text, got[0].range.start).unwrap();
        assert_eq!(&d.text[start..start + 4], "main");
        assert!(d.text[..start].ends_with("'palettes' => [\n        '"));
    }

    #[test]
    fn tc2_elsewhere_gives_nothing() {
        let _m = setup();
        let d = doc(TABLE);
        assert!(definition_at(&d, at_in(&d, "Thing", 1)).is_empty());
    }

    // ---- TC-3 ----

    fn codes(d: &[Diagnostic]) -> Vec<&str> {
        d.iter().filter_map(|d| d.code.as_deref()).collect()
    }

    #[test]
    fn tc3_clean_file_has_no_diagnostics() {
        let _m = setup();
        assert!(diagnostics(&doc(TABLE)).is_empty());
    }

    #[test]
    fn tc3_unknown_field_is_a_warning_on_the_name() {
        let _m = setup();
        let src = TABLE.replace("title, --palette", "title, ghost;Label, --palette");
        let got = diagnostics(&doc(&src));
        assert_eq!(codes(&got), ["T3-TCA-UNKNOWN-FIELD"]);
        assert_eq!(got[0].severity, Severity::Warning);
        let start = text::offset(&src, got[0].range.start).unwrap();
        let end = text::offset(&src, got[0].range.end).unwrap();
        assert_eq!(&src[start..end], "ghost");
    }

    #[test]
    fn tc3_two_items_without_a_comma_say_so() {
        let _m = setup();
        let src = TABLE.replace("title, --palette", "title\n --palette");
        let got = diagnostics(&doc(&src));
        assert_eq!(codes(&got), ["T3-TCA-UNKNOWN-FIELD"], "{got:?}");
        assert!(
            got[0].message.contains("Missing comma"),
            "{}",
            got[0].message
        );
    }

    #[test]
    fn tc3_special_items_are_not_fields() {
        let _m = setup();
        let src = TABLE.replace(
            "title, --palette--;;main, body",
            "--div--;Tab, title,\n --linebreak--, --passthrough--, body",
        );
        assert!(diagnostics(&doc(&src)).is_empty());
    }

    #[test]
    fn tc3_unknown_palette_is_reported_on_its_name() {
        let _m = setup();
        let src = TABLE.replace("--palette--;;main", "--palette--;Look;nope");
        let got = diagnostics(&doc(&src));
        assert_eq!(codes(&got), ["T3-TCA-UNKNOWN-PALETTE"]);
        let start = text::offset(&src, got[0].range.start).unwrap();
        assert_eq!(&src[start..start + 4], "nope");
    }

    #[test]
    fn tc3_overrides_without_local_columns_are_skipped() {
        let _m = setup();
        let src = "<?php\n$GLOBALS['TCA']['tt_content']['types']['x']['showitem'] = 'header, --palette--;;frames';\n";
        let d = doc_at(
            "/p/packages/e/Configuration/TCA/Overrides/tt_content.php",
            "php",
            src,
        );
        assert!(diagnostics(&d).is_empty());
        let src = "<?php return ['types' => ['0' => ['showitem' => 'header, --palette--;;frames']], 'palettes' => ['a' => ['showitem' => 'x']]];";
        let d = doc_at(
            "/p/packages/e/Configuration/TCA/Overrides/tt_content.php",
            "php",
            src,
        );
        assert!(diagnostics(&d).is_empty());
    }

    #[test]
    fn tc3_columns_derived_from_ctrl_are_known() {
        let _m = setup();
        let src = "<?php return ['ctrl' => ['languageField' => 'sys_language_uid', 'enablecolumns' => ['disabled' => 'hidden', 'starttime' => 'starttime']], 'columns' => ['a' => []], 'types' => ['0' => ['showitem' => 'a, sys_language_uid, rowDescription, hidden, starttime, endtime']]];";
        let got = diagnostics(&doc(src));
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].message.contains("endtime"));
    }

    #[test]
    fn tc3_complete_override_definitions_are_checked() {
        let _m = setup();
        let src = "<?php return ['columns' => ['a' => []], 'types' => ['0' => ['showitem' => 'a, ghost']]];";
        let d = doc_at(
            "/p/packages/e/Configuration/TCA/Overrides/tx_e_thing.php",
            "php",
            src,
        );
        assert_eq!(codes(&diagnostics(&d)), ["T3-TCA-UNKNOWN-FIELD"]);
    }

    #[test]
    fn tc3_non_tca_documents_are_ignored() {
        let _m = setup();
        let src = TABLE.replace("title, --palette", "ghost, --palette");
        assert!(diagnostics(&doc_at("/p/packages/e/Classes/A.php", "php", &src)).is_empty());
        assert!(diagnostics(&doc_at(PATH, "html", &src)).is_empty());
    }

    /// Reads the real tree named by `T3_PROJECT_ROOT` (read only) and prints counts and timings only.
    #[test]
    #[ignore = "reads the real project tree from T3_PROJECT_ROOT"]
    fn real_tree_tca_diagnostics() {
        use std::collections::BTreeMap;
        use std::time::Instant;
        let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
            eprintln!("T3_PROJECT_ROOT not set, skipping");
            return;
        };
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let path = e.path();
                let name = e.file_name();
                let name = name.to_string_lossy();
                if path.is_dir() {
                    if !matches!(
                        name.as_ref(),
                        ".git" | "node_modules" | "vendor" | "var" | ".kiro"
                    ) {
                        walk(&path, out);
                    }
                } else if name.ends_with(".php")
                    && path.to_string_lossy().contains("/Configuration/TCA/")
                {
                    out.push(path);
                }
            }
        }
        let mut files = Vec::new();
        walk(std::path::Path::new(&root), &mut files);
        let mock = MockHost::install();
        mock.set_project_root(Some(&root));
        let mut docs = Vec::new();
        for f in &files {
            let Ok(src) = std::fs::read_to_string(f) else {
                continue;
            };
            let path = f.to_string_lossy().to_string();
            mock.add_file(&path, &src);
            docs.push(doc_at(&path, "php", &src));
        }
        let start = Instant::now();
        let (mut with, mut total) = (0usize, 0usize);
        let mut by_code: BTreeMap<String, usize> = BTreeMap::new();
        let (mut slowest, mut slowest_ms) = (String::new(), 0u128);
        for d in &docs {
            let t = Instant::now();
            let got = diagnostics(d);
            let ms = t.elapsed().as_millis();
            if ms >= slowest_ms {
                slowest_ms = ms;
                slowest = d.path.rsplit('/').next().unwrap_or_default().to_string();
            }
            if !got.is_empty() {
                with += 1;
            }
            for g in got {
                total += 1;
                *by_code.entry(g.code.unwrap_or_default()).or_default() += 1;
            }
        }
        eprintln!(
            "tca files: {}, with diagnostics: {with}, diagnostics: {total}, by code: {by_code:?}, slowest: {slowest} ({slowest_ms} ms), total: {} ms",
            docs.len(),
            start.elapsed().as_millis()
        );
    }
}
