//! t3idea-typoscript: pure logic for TypoScript and TSconfig text.
//!
//! No filesystem, no network, no clock. All ranges are UTF-8 byte ranges into
//! the input text. Nothing here panics on any input.

mod parser;

use std::ops::Range;

/// Which flavour of file the text comes from. The grammar is the same; the
/// kind is only copied into [`Entry::kind`] for the project index.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum SourceKind {
    /// `setup.typoscript` and friends.
    Setup,
    /// `constants.typoscript` and friends.
    Constants,
    /// `.tsconfig` (page or user TSconfig).
    TsConfig,
}

/// Kind of a highlighted span.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// `#`, `//` or `/* */` comment.
    Comment,
    /// `=`, `<`, `=<`, `<=`, `>`, `:=`.
    Operator,
    /// `{$a.b.c}` including the braces.
    ConstantRef,
    /// Value that looks like a content object name (`TEXT`, `COA`, ...).
    ObjectType,
    /// Property path on the left of an operator, or the source of a copy.
    PropertyPath,
    /// Any other value, including a multi-line value body.
    Value,
    /// A whole condition line such as `[loginUser('*')]` or `[END]`.
    Condition,
    /// A whole `@import` or `<INCLUDE_TYPOSCRIPT:` line.
    Import,
    /// `{`, `}`, `(` or `)` delimiting a block or multi-line value.
    Brace,
}

/// One highlighted span.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// Byte range of the span.
    pub range: Range<usize>,
    /// What the span is.
    pub kind: TokenKind,
    /// Always `false` here: the caller sets it for property paths it knows.
    pub known: bool,
}

/// Assignment operator of an [`Entry`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Operator {
    /// `=`
    Assign,
    /// `(` ... `)`
    MultiLine,
    /// `<` copy.
    Copy,
    /// `=<` (or legacy `<=`) reference.
    Reference,
    /// `>` unset.
    Unset,
    /// `:=` with a modifier function.
    Modify,
}

/// One assignment, with nested blocks resolved to a full dotted path.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    /// Full dotted path, e.g. `lib.menu.main`.
    pub path: String,
    /// The operator used.
    pub operator: Operator,
    /// Value text (for copy and reference: the source as written).
    pub value: String,
    /// Resolved full source path for `<` and `=<`; `None` otherwise.
    pub source: Option<String>,
    /// Byte range of the path as written on its line.
    pub path_range: Range<usize>,
    /// Byte range of the value (empty range for `>`).
    pub value_range: Range<usize>,
    /// Kind supplied by the caller.
    pub kind: SourceKind,
}

/// An `@import` or deprecated `<INCLUDE_TYPOSCRIPT:` occurrence.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Import {
    /// Target string: the quoted text of `@import`, or the `source` attribute
    /// of INCLUDE_TYPOSCRIPT (e.g. `FILE:EXT:a/b.typoscript`).
    pub target: String,
    /// Byte range of the target text (without quotes).
    pub target_range: Range<usize>,
    /// Byte range of the whole line, without line break.
    pub line_range: Range<usize>,
    /// `true` for `<INCLUDE_TYPOSCRIPT:`.
    pub deprecated: bool,
}

/// What a fold range covers.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum FoldKind {
    /// `path { ... }`
    Block,
    /// `path ( ... )`
    MultiLine,
    /// `/* ... */`
    Comment,
    /// From a condition line to the line before the next condition or `[END]`.
    Condition,
}

/// A foldable range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Fold {
    /// Byte range, from the start of the first line to the end of the last.
    pub range: Range<usize>,
    /// What it covers.
    pub kind: FoldKind,
}

/// Outline entry for a block.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Symbol {
    /// Path as written in the block header (`menu` in `lib { menu { } }`).
    pub name: String,
    /// Full dotted path.
    pub path: String,
    /// Nesting depth, 0 for top level.
    pub depth: usize,
    /// Byte range of the name in the header.
    pub name_range: Range<usize>,
    /// Byte range of the whole block.
    pub range: Range<usize>,
}

/// Diagnostic severity.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Severity {
    /// Must be fixed.
    Error,
    /// Probably wrong.
    Warning,
}

/// A problem found in the text.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Diagnostic {
    /// Byte range to underline.
    pub range: Range<usize>,
    /// Severity.
    pub severity: Severity,
    /// Stable code: `TS001` unclosed block, `TS002` stray `}`,
    /// `TS003` missing operator, `TS004` unterminated multi-line value,
    /// `TS005` `@import` without quoted target, `TS006` unterminated comment,
    /// `TS007` `*/` that closes no comment.
    pub code: &'static str,
    /// Human readable message (English).
    pub message: String,
}

#[derive(Debug, Clone)]
pub(crate) struct LineInfo {
    pub indent: Range<usize>,
    pub depth: usize,
    pub formattable: bool,
}

#[derive(Debug, Clone)]
pub(crate) struct PathRef {
    pub range: Range<usize>,
    pub base: String,
}

/// Everything the parser finds in one text.
#[derive(Debug, Clone, Default)]
pub struct Parsed {
    /// Highlight tokens in source order.
    pub tokens: Vec<Token>,
    /// All assignments.
    pub entries: Vec<Entry>,
    /// All `@import` and INCLUDE_TYPOSCRIPT lines.
    pub imports: Vec<Import>,
    /// Fold ranges.
    pub folds: Vec<Fold>,
    /// Block outline, in source order.
    pub symbols: Vec<Symbol>,
    /// Problems.
    pub diagnostics: Vec<Diagnostic>,
    pub(crate) lines: Vec<LineInfo>,
    pub(crate) paths: Vec<PathRef>,
}

/// Parse `text`. Never panics.
pub fn parse(text: &str, kind: SourceKind) -> Parsed {
    parser::parse_text(text, kind)
}

/// Every assignment in `text` (shortcut for `parse(..).entries`).
pub fn entries(text: &str, kind: SourceKind) -> Vec<Entry> {
    parse(text, kind).entries
}

/// A text replacement.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Edit {
    /// Range to replace.
    pub range: Range<usize>,
    /// Replacement text.
    pub new_text: String,
}

/// Minimal edits (indentation only) that format `text`; empty when already formatted.
pub fn format_edits(text: &str) -> Vec<Edit> {
    parse(text, SourceKind::Setup)
        .lines
        .iter()
        .filter(|l| l.formattable)
        .filter_map(|l| {
            let want = "  ".repeat(l.depth);
            (text[l.indent.clone()] != want).then(|| Edit {
                range: l.indent.clone(),
                new_text: want,
            })
        })
        .collect()
}

/// `text` with [`format_edits`] applied.
pub fn format(text: &str) -> String {
    let mut out = text.to_string();
    for e in format_edits(text).iter().rev() {
        out.replace_range(e.range.clone(), &e.new_text);
    }
    out
}

/// What is under the cursor.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Target {
    /// A segment of a property path.
    Path {
        /// Byte range of the segment.
        segment: Range<usize>,
        /// Full dotted path up to and including the segment.
        path: String,
    },
    /// A `{$constant}`; `name` is without `{$` and `}`.
    Constant {
        /// Constant name.
        name: String,
        /// Range including braces.
        range: Range<usize>,
    },
    /// The target string of an `@import` or INCLUDE_TYPOSCRIPT.
    ImportTarget {
        /// Target text.
        text: String,
        /// Its range.
        range: Range<usize>,
    },
    /// An `EXT:vendor/path` word inside a value.
    ExtPath {
        /// The word starting at `EXT:`.
        text: String,
        /// Its range.
        range: Range<usize>,
    },
}

/// What is under byte `offset`, if anything. Never panics.
pub fn at_offset(text: &str, offset: usize, kind: SourceKind) -> Option<Target> {
    if offset > text.len() || !text.is_char_boundary(offset) {
        return None;
    }
    let p = parse(text, kind);
    let inside = |r: &Range<usize>| r.start <= offset && offset <= r.end;
    if let Some(i) = p.imports.iter().find(|i| inside(&i.target_range)) {
        return Some(Target::ImportTarget {
            text: i.target.clone(),
            range: i.target_range.clone(),
        });
    }
    if let Some(t) = p
        .tokens
        .iter()
        .find(|t| t.kind == TokenKind::ConstantRef && inside(&t.range))
    {
        let name = text[t.range.start + 2..t.range.end].trim_end_matches('}');
        return Some(Target::Constant {
            name: name.to_string(),
            range: t.range.clone(),
        });
    }
    if let Some(r) = p.paths.iter().find(|r| inside(&r.range)) {
        let written = &text[r.range.clone()];
        let rel = offset - r.range.start;
        let seg_start = written[..rel].rfind('.').map_or(0, |i| i + 1);
        let seg_end = written[rel..].find('.').map_or(written.len(), |i| rel + i);
        return Some(Target::Path {
            segment: r.range.start + seg_start..r.range.start + seg_end,
            path: join_path(&r.base, &written[..seg_end]),
        });
    }
    if let Some(t) = p
        .tokens
        .iter()
        .find(|t| t.kind == TokenKind::Value && inside(&t.range))
    {
        let stop = |c: char| {
            c.is_whitespace() || matches!(c, ',' | '\'' | '"' | '(' | ')' | '<' | '>' | '{' | '}')
        };
        let v = &text[t.range.clone()];
        let rel = offset - t.range.start;
        let a = v[..rel]
            .rfind(stop)
            .map_or(0, |i| i + v[i..].chars().next().map_or(1, char::len_utf8));
        let b = v[rel..].find(stop).map_or(v.len(), |i| rel + i);
        let word = &v[a..b];
        if let Some(i) = word.find("EXT:") {
            let r = t.range.start + a + i..t.range.start + b;
            return Some(Target::ExtPath {
                text: text[r.clone()].to_string(),
                range: r,
            });
        }
    }
    None
}

fn join_path(base: &str, rest: &str) -> String {
    if base.is_empty() {
        rest.to_string()
    } else {
        format!("{base}.{rest}")
    }
}

/// Why an INCLUDE_TYPOSCRIPT line cannot be converted.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConvertError {
    /// No `source="..."` attribute found.
    NoSource,
    /// A `condition=` attribute has no `@import` equivalent.
    ConditionNotConvertible,
    /// `@import` cannot load the target as it is: not an `EXT:` file ending in `.typoscript` or
    /// `.tsconfig`, or a folder (recursive in the legacy syntax). A file must be moved or
    /// renamed first.
    NeedsFileChanges,
}

/// Replacement `@import` text for one `<INCLUDE_TYPOSCRIPT: ...>` line, only when it loads the
/// same TypoScript: `FILE:EXT:x.typoscript` (or `.tsconfig`) becomes `@import 'EXT:x.typoscript'`.
/// After the TYPO3 13.4 migration guide (Deprecation-105171), `@import` loads only `EXT:` files
/// with those endings and no folder recursively, so a `.txt` or `.ts` file, a path outside an
/// extension and any `DIR:` include give `Err(NeedsFileChanges)`. A `condition=` attribute gives
/// `Err(ConditionNotConvertible)`.
pub fn convert_include(line: &str) -> Result<String, ConvertError> {
    let attr = |name: &str| {
        let key = format!("{name}=\"");
        let a = line.find(&key)? + key.len();
        line[a..].find('"').map(|j| &line[a..a + j])
    };
    let src = attr("source").ok_or(ConvertError::NoSource)?;
    if line.contains("condition=") {
        return Err(ConvertError::ConditionNotConvertible);
    }
    if src.starts_with("DIR:") {
        return Err(ConvertError::NeedsFileChanges);
    }
    let file = src.strip_prefix("FILE:").ok_or(ConvertError::NoSource)?;
    if file.starts_with("EXT:") && (file.ends_with(".typoscript") || file.ends_with(".tsconfig")) {
        Ok(format!("@import '{file}'"))
    } else {
        Err(ConvertError::NeedsFileChanges)
    }
}
