//! Default/translation diff and text edits.

use std::ops::Range;

use crate::{TextEdit, XlfFile};

/// A key present in the default file but absent from a translation.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MissingKey {
    /// The key.
    pub key: String,
    /// Source text of the default file.
    pub source: Option<String>,
}

/// Result of [`diff_labels`].
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct LabelDiff {
    /// Keys missing from the translation.
    pub missing: Vec<MissingKey>,
    /// Range in the translation file where `missing` is reported (the `<file>` start tag).
    pub missing_range: Option<Range<usize>>,
    /// Keys left over in the translation: key and byte range of its `id` value there.
    pub leftover: Vec<(String, Range<usize>)>,
}

/// Compares the default file with a translation (LB-5).
pub fn diff_labels(default: &XlfFile, translation: &XlfFile) -> LabelDiff {
    let has = |f: &XlfFile, k: &str| f.units.iter().any(|u| u.id == k);
    // shortcut: O(n*m) lookups; fine for hundreds of keys, use a HashSet beyond ~10k.
    LabelDiff {
        missing: default
            .units
            .iter()
            .filter(|u| !has(translation, &u.id))
            .map(|u| MissingKey {
                key: u.id.clone(),
                source: u.source.clone(),
            })
            .collect(),
        missing_range: translation.file_tag_range.clone(),
        leftover: translation
            .units
            .iter()
            .filter(|u| !has(default, &u.id))
            .map(|u| (u.id.clone(), u.id_range.clone()))
            .collect(),
    }
}

/// True if `key` is usable as a label key: non-empty, no whitespace, none of `<>&"':`.
pub(crate) fn is_valid_key(key: &str) -> bool {
    !key.is_empty()
        && !key
            .chars()
            .any(|c| c.is_whitespace() || c.is_control() || "<>&\"':".contains(c))
}

/// Quick fix: edit that inserts `<trans-unit id="key"><source>source</source></trans-unit>`
/// before `</body>` of `text` (the text `file` was parsed from), matching indentation.
/// Returns `None` if the file has no `</body>` or `key` is invalid.
pub fn insert_trans_unit(text: &str, file: &XlfFile, key: &str, source: &str) -> Option<TextEdit> {
    let body_end = file.body_end.filter(|&e| text.is_char_boundary(e))?;
    if !is_valid_key(key) {
        return None;
    }
    let nl = if text.contains("\r\n") { "\r\n" } else { "\n" };
    let line_start = text[..body_end].rfind('\n').map_or(0, |i| i + 1);
    let own_line = text[line_start..body_end].trim().is_empty();
    let indent_of = |from: usize| -> &str {
        let line = &text[from..];
        &line[..line.len() - line.trim_start_matches([' ', '\t']).len()]
    };
    let body_indent = indent_of(line_start);
    let step = if body_indent.contains('\t') {
        "\t"
    } else {
        "  "
    };
    let unit_indent = file
        .units
        .last()
        .and_then(|u| {
            let ls = text[..u.range.start].rfind('\n').map_or(0, |i| i + 1);
            text[ls..u.range.start]
                .trim()
                .is_empty()
                .then(|| &text[ls..u.range.start])
        })
        .map_or_else(|| format!("{body_indent}{step}"), str::to_string);
    let src = source
        .replace('&', "&amp;")
        .replace('<', "&lt;")
        .replace('>', "&gt;");
    let block = format!(
        "{u}<trans-unit id=\"{key}\">{nl}{u}{step}<source>{src}</source>{nl}{u}</trans-unit>",
        u = unit_indent
    );
    Some(if own_line {
        TextEdit {
            range: line_start..line_start,
            new_text: format!("{block}{nl}"),
        }
    } else {
        TextEdit {
            range: body_end..body_end,
            new_text: format!("{nl}{block}{nl}{body_indent}"),
        }
    })
}

/// Edit renaming the `id` of unit `key` to `new_key`; covers only the attribute value.
/// `None` if `key` is not found, `new_key` is invalid, or `new_key` already exists.
pub fn rename_unit_id(file: &XlfFile, key: &str, new_key: &str) -> Option<TextEdit> {
    if !is_valid_key(new_key) || file.units.iter().any(|u| u.id == new_key) {
        return None;
    }
    let unit = file.units.iter().find(|u| u.id == key)?;
    Some(TextEdit {
        range: unit.id_range.clone(),
        new_text: new_key.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_xlf;

    fn apply(text: &str, e: &TextEdit) -> String {
        let mut s = text.to_string();
        s.replace_range(e.range.clone(), &e.new_text);
        s
    }

    const DEF: &str = "<xliff><file source-language=\"en\">\n\t<body>\n\t\t<trans-unit id=\"a\"><source>A</source></trans-unit>\n\t\t<trans-unit id=\"b\"><source>B</source></trans-unit>\n\t</body>\n</file></xliff>\n";
    const DE: &str = "<xliff><file source-language=\"en\" target-language=\"de\">\n  <body>\n    <trans-unit id=\"a\"><source>A</source><target>Ä</target></trans-unit>\n    <trans-unit id=\"z\"><source>Z</source></trans-unit>\n  </body>\n</file></xliff>\n";

    #[test]
    fn lb5_diff() {
        let d = diff_labels(&parse_xlf(DEF), &parse_xlf(DE));
        assert_eq!(
            d.missing,
            vec![MissingKey {
                key: "b".into(),
                source: Some("B".into())
            }]
        );
        assert!(DE[d.missing_range.unwrap()].starts_with("<file "));
        assert_eq!(d.leftover.len(), 1);
        assert_eq!(d.leftover[0].0, "z");
        assert_eq!(&DE[d.leftover[0].1.clone()], "z");
    }

    #[test]
    fn lb5_quick_fix_tabs() {
        let e = insert_trans_unit(DEF, &parse_xlf(DEF), "c.d", "Tom & <Jerry>").unwrap();
        let out = apply(DEF, &e);
        assert!(
            out.contains("\t\t<trans-unit id=\"c.d\">\n\t\t\t<source>Tom &amp; &lt;Jerry&gt;</source>\n\t\t</trans-unit>\n\t</body>"),
            "{out}"
        );
        let f = parse_xlf(&out);
        assert_eq!(f.units.len(), 3);
        assert_eq!(f.units[2].source.as_deref(), Some("Tom & <Jerry>"));
    }

    #[test]
    fn lb5_quick_fix_spaces_crlf_and_inline_body() {
        let t = DE.replace('\n', "\r\n");
        let out = apply(
            &t,
            &insert_trans_unit(&t, &parse_xlf(&t), "n", "N").unwrap(),
        );
        assert!(
            out.contains("    <trans-unit id=\"n\">\r\n      <source>N</source>\r\n    </trans-unit>\r\n  </body>"),
            "{out:?}"
        );
        let t = "<file><body></body></file>";
        let out = apply(t, &insert_trans_unit(t, &parse_xlf(t), "n", "N").unwrap());
        assert_eq!(parse_xlf(&out).units.len(), 1);
    }

    #[test]
    fn lb5_quick_fix_none_cases() {
        assert!(insert_trans_unit("<file/>", &parse_xlf("<file/>"), "k", "s").is_none());
        assert!(insert_trans_unit(DEF, &parse_xlf(DEF), "bad key", "s").is_none());
    }

    #[test]
    fn lb6_rename_id() {
        let f = parse_xlf(DEF);
        let e = rename_unit_id(&f, "a", "a.new").unwrap();
        assert_eq!(&DEF[e.range.clone()], "a");
        assert!(apply(DEF, &e).contains("<trans-unit id=\"a.new\"><source>A</source>"));
        assert!(rename_unit_id(&f, "nope", "x").is_none());
        assert!(rename_unit_id(&f, "a", "b").is_none());
        assert!(rename_unit_id(&f, "a", "").is_none());
    }
}
