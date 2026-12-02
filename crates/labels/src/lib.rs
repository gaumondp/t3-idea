//! t3idea-labels: pure logic for TYPO3 translation labels (XLIFF 1.2 `.xlf`).
//! No OpenIDEA API, no I/O. All ranges are UTF-8 byte ranges.

mod diff;
mod index;
mod lll;
mod xlf;

use std::ops::Range;

pub use diff::{LabelDiff, MissingKey, diff_labels, insert_trans_unit, rename_unit_id};
pub use index::{IndexedLabel, LabelIndex};
pub use lll::{
    DEFAULT_LABEL_PATH, LabelRef, LllRef, find_lll_refs, parse_ext_ref, parse_lll,
    resolve_short_key,
};
pub use xlf::{LangFile, Unit, XlfFile, parse_lang_file_name, parse_xlf};

/// A text replacement: replace `range` of the original text with `new_text`.
/// An empty `range` is a pure insertion.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TextEdit {
    /// Byte range of the original text to replace.
    pub range: Range<usize>,
    /// Replacement text.
    pub new_text: String,
}
