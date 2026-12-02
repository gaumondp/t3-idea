//! `LLL:EXT:ext/path.xlf:key` references and short keys.

use std::ops::Range;

use crate::TextEdit;

/// Default label file of an extension, used to resolve short keys.
pub const DEFAULT_LABEL_PATH: &str = "Resources/Private/Language/locallang.xlf";

/// A resolved label location: extension key, file path inside the extension, label key.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LabelRef {
    /// Extension key, e.g. `my_ext`.
    pub ext_key: String,
    /// Path inside the extension, e.g. `Resources/Private/Language/locallang.xlf`.
    pub path: String,
    /// Label key, e.g. `some.key`.
    pub key: String,
}

/// A (possibly partial) `LLL:EXT:` or `EXT:` reference with the ranges of its parts.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LllRef {
    /// Whole reference, including the `LLL:` prefix when present.
    pub range: Range<usize>,
    /// File part `EXT:ext/path.xlf` (without `LLL:`, without the key).
    pub file_range: Range<usize>,
    /// Key part after the colon following the file; `None` while that colon is not typed yet.
    pub key_range: Option<Range<usize>>,
    /// Extension key (may be partial or empty while typing).
    pub ext_key: String,
    /// Path inside the extension (may be partial or empty).
    pub path: String,
    /// Key, `None` when no colon after the file was typed; `Some("")` for `...xlf:`.
    pub key: Option<String>,
}

impl LllRef {
    /// Edit that replaces exactly the key part with `new_key`.
    /// Returns `None` when the reference has no key part or `new_key` is not a valid key.
    pub fn rename_key(&self, new_key: &str) -> Option<TextEdit> {
        let range = self.key_range.clone()?;
        crate::diff::is_valid_key(new_key).then(|| TextEdit {
            range,
            new_text: new_key.to_string(),
        })
    }
}

/// Parses a reference that spans the whole of `s`, e.g. `LLL:EXT:my_ext/a/locallang.xlf:k`.
/// Partial references (`LLL:EXT:my_ext/Res`, `...xlf:`) are accepted.
/// Ranges are relative to `s`. Returns `None` if `s` does not start with `LLL:EXT:`.
pub fn parse_lll(s: &str) -> Option<LllRef> {
    parse_at(s, 0, s.len(), true)
}

/// Like [`parse_lll`] for the `EXT:ext/path.xlf:key` form without the `LLL:` prefix.
pub fn parse_ext_ref(s: &str) -> Option<LllRef> {
    parse_at(s, 0, s.len(), false)
}

/// Parses `s[start..end]` as a reference; ranges are absolute in `s`.
fn parse_at(s: &str, start: usize, end: usize, lll: bool) -> Option<LllRef> {
    let t = s.get(start..end)?;
    let prefix = if lll { "LLL:EXT:" } else { "EXT:" };
    t.strip_prefix(prefix)?;
    let after_ext = start + prefix.len();
    let file_start = if lll { start + 4 } else { start };
    let rest = &s[after_ext..end];
    let colon = rest.find(':');
    let file_end = after_ext + colon.unwrap_or(rest.len());
    let file_part = &rest[..file_end - after_ext];
    let (ext_key, path) = file_part.split_once('/').unwrap_or((file_part, ""));
    Some(LllRef {
        range: start..end,
        file_range: file_start..file_end,
        key_range: colon.map(|_| file_end + 1..end),
        ext_key: ext_key.to_string(),
        path: path.to_string(),
        key: colon.map(|_| s[file_end + 1..end].to_string()),
    })
}

/// Finds every `LLL:EXT:` reference in `text` (complete or partial) with absolute byte ranges.
/// A reference ends at the first character that is not ASCII alphanumeric or one of `_.-/:`;
/// trailing dots (sentence end) are not part of it.
pub fn find_lll_refs(text: &str) -> Vec<LllRef> {
    text.match_indices("LLL:EXT:")
        .filter_map(|(start, _)| {
            let len = text[start..]
                .find(|c: char| !(c.is_ascii_alphanumeric() || "_.-/:".contains(c)))
                .unwrap_or(text.len() - start);
            let end = start + text[start..start + len].trim_end_matches('.').len();
            parse_at(text, start, end, true)
        })
        .collect()
}

/// Resolves the key of `f:translate` used in the template of extension `ext_key`.
/// A short key maps to [`DEFAULT_LABEL_PATH`]; `LLL:EXT:` and `EXT:` forms are passed through.
/// Returns `None` for an empty key or an incomplete reference.
pub fn resolve_short_key(ext_key: &str, key: &str) -> Option<LabelRef> {
    if key.starts_with("LLL:") || key.starts_with("EXT:") {
        let r = parse_lll(key).or_else(|| parse_ext_ref(key))?;
        let k = r.key.filter(|k| !k.is_empty())?;
        return Some(LabelRef {
            ext_key: r.ext_key,
            path: r.path,
            key: k,
        });
    }
    (!key.is_empty()).then(|| LabelRef {
        ext_key: ext_key.to_string(),
        path: DEFAULT_LABEL_PATH.to_string(),
        key: key.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const F: &str = "LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:some.key";

    #[test]
    fn lb2_parse_full() {
        let r = parse_lll(F).unwrap();
        assert_eq!(r.ext_key, "my_ext");
        assert_eq!(r.path, "Resources/Private/Language/locallang.xlf");
        assert_eq!(r.key.as_deref(), Some("some.key"));
        assert_eq!(r.range, 0..F.len());
        assert_eq!(
            &F[r.file_range.clone()],
            "EXT:my_ext/Resources/Private/Language/locallang.xlf"
        );
        assert_eq!(&F[r.key_range.clone().unwrap()], "some.key");
    }

    #[test]
    fn lb2_parse_partial_prefix_with_colon() {
        let s = "LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:";
        let r = parse_lll(s).unwrap();
        assert_eq!(r.key.as_deref(), Some(""));
        assert_eq!(r.key_range, Some(s.len()..s.len()));
    }

    #[test]
    fn lb2_parse_partial_path_and_ext() {
        let r = parse_lll("LLL:EXT:my_ext/Res").unwrap();
        assert_eq!(
            (r.ext_key.as_str(), r.path.as_str(), r.key.clone()),
            ("my_ext", "Res", None)
        );
        assert!(r.key_range.is_none());
        let r = parse_lll("LLL:EXT:my_e").unwrap();
        assert_eq!((r.ext_key.as_str(), r.path.as_str()), ("my_e", ""));
        let r = parse_lll("LLL:EXT:").unwrap();
        assert_eq!(r.ext_key, "");
    }

    #[test]
    fn lb2_parse_rejects_other() {
        assert!(parse_lll("LLL:fileadmin/x.xlf:k").is_none());
        assert!(parse_lll("foo").is_none());
        assert!(parse_lll("LLL:").is_none());
    }

    #[test]
    fn lb2_parse_ext_without_lll() {
        let s = "EXT:my_ext/Resources/Private/Language/locallang.xlf:k";
        let r = parse_ext_ref(s).unwrap();
        assert_eq!(r.range, 0..s.len());
        assert_eq!(r.file_range, 0..s.len() - 2);
        assert_eq!(r.key.as_deref(), Some("k"));
    }

    #[test]
    fn lb2_find_in_text_with_ranges() {
        let text = format!("a = '{F}' b\n<f:translate key=\"{F}\" />, LLL:EXT:x/y.xlf: end");
        let refs = find_lll_refs(&text);
        assert_eq!(refs.len(), 3);
        assert_eq!(&text[refs[0].range.clone()], F);
        assert_eq!(&text[refs[0].key_range.clone().unwrap()], "some.key");
        assert_eq!(&text[refs[1].range.clone()], F);
        assert_eq!(&text[refs[2].range.clone()], "LLL:EXT:x/y.xlf:");
        assert_eq!(refs[2].key.as_deref(), Some(""));
    }

    #[test]
    fn lb2_find_trims_trailing_dot_and_handles_unicode() {
        let text = "é LLL:EXT:a/b.xlf:k.é";
        let refs = find_lll_refs(text);
        assert_eq!(&text[refs[0].range.clone()], "LLL:EXT:a/b.xlf:k");
        let text = "see LLL:EXT:a/b.xlf:k.";
        assert_eq!(
            &text[find_lll_refs(text)[0].range.clone()],
            "LLL:EXT:a/b.xlf:k"
        );
    }

    #[test]
    fn lb2_short_key_resolution() {
        let r = resolve_short_key("my_ext", "foo.bar").unwrap();
        assert_eq!(
            r,
            LabelRef {
                ext_key: "my_ext".into(),
                path: DEFAULT_LABEL_PATH.into(),
                key: "foo.bar".into()
            }
        );
        let r = resolve_short_key("my_ext", F).unwrap();
        assert_eq!((r.ext_key.as_str(), r.key.as_str()), ("my_ext", "some.key"));
        let r = resolve_short_key("other", "EXT:z/Resources/Private/Language/db.xlf:k").unwrap();
        assert_eq!(
            (r.ext_key.as_str(), r.path.as_str(), r.key.as_str()),
            ("z", "Resources/Private/Language/db.xlf", "k")
        );
        assert!(resolve_short_key("my_ext", "").is_none());
        assert!(resolve_short_key("my_ext", "LLL:EXT:z/a.xlf:").is_none());
        assert!(resolve_short_key("my_ext", "LLL:EXT:z/a.xlf").is_none());
    }

    #[test]
    fn lb6_rename_in_reference_covers_only_key() {
        let r = parse_lll(F).unwrap();
        let e = r.rename_key("new.key").unwrap();
        let mut out = F.to_string();
        out.replace_range(e.range, &e.new_text);
        assert_eq!(
            out,
            "LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:new.key"
        );
        assert!(
            parse_lll("LLL:EXT:a/b.xlf")
                .unwrap()
                .rename_key("x")
                .is_none()
        );
        assert!(r.rename_key("bad key").is_none());
    }
}
