//! t3idea-fluid: pure logic for TYPO3 Fluid templates (v13 and v14).
//!
//! No OpenIDEA API, no filesystem, no network. Every function takes `&str` and
//! returns plain values. All ranges are UTF-8 byte ranges (`Range<usize>`).

mod intent;
mod lex;
mod namespaces;
mod refs;
mod tags;

pub use intent::{TextEdit, comment_to_fluid, inline_to_tag, tag_to_inline};
pub use lex::{Token, TokenKind, scan_inline};
pub use namespaces::Namespaces;
pub use refs::{NameRef, RefKind, find_references, find_sections, variables_at};
pub use tags::{ArgumentRef, UsageForm, ViewHelperUsage, find_viewhelpers};
