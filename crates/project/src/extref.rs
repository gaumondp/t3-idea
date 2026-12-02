//! XC-1 and TS-8: find `EXT:ext_key/path` references and describe completion context.

use std::ops::Range;

/// Prefix written directly before `EXT:`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RefPrefix {
    /// No known prefix.
    None,
    /// `FILE:EXT:...`
    File,
    /// `LLL:EXT:...`. The path stops at the `:` that precedes the label key.
    Lll,
}

/// One `EXT:` reference.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ExtRef {
    /// Whole reference from `EXT:` to the end of the path (the `FILE:`/`LLL:` prefix is excluded).
    pub range: Range<usize>,
    /// Extension key part (between `EXT:` and the first `/`).
    pub ext_key: Range<usize>,
    /// Path part after the first `/` (empty range at the end when there is no path).
    pub path: Range<usize>,
    /// `FILE:` or `LLL:` prefix flag. Such a reference is reported once, never twice.
    pub prefix: RefPrefix,
}

/// Finds every `EXT:` reference in `text`, in order.
pub fn find_ext_refs(text: &str) -> Vec<ExtRef> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    for (i, _) in text.match_indices("EXT:") {
        if i > 0 && is_word(b[i - 1]) {
            continue;
        }
        let prefix = if text[..i].ends_with("LLL:") {
            RefPrefix::Lll
        } else if text[..i].ends_with("FILE:") {
            RefPrefix::File
        } else {
            RefPrefix::None
        };
        let key_start = i + 4;
        let key_end = key_start + b[key_start..].iter().take_while(|&&c| is_key(c)).count();
        if key_end == key_start {
            continue;
        }
        let (path, end) = if b.get(key_end) == Some(&b'/') {
            let ps = key_end + 1;
            let len = b[ps..]
                .iter()
                .take_while(|&&c| !is_stop(c) && !(prefix == RefPrefix::Lll && c == b':'))
                .count();
            (ps..ps + len, ps + len)
        } else {
            (key_end..key_end, key_end)
        };
        out.push(ExtRef {
            range: i..end,
            ext_key: key_start..key_end,
            path,
            prefix,
        });
    }
    out
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn is_key(c: u8) -> bool {
    is_word(c) || c == b'-'
}

/// Bytes that end a reference: quotes, whitespace, `)`, `}`, `<`, `>` (and the backtick).
fn is_stop(c: u8) -> bool {
    matches!(c, b'\'' | b'"' | b'`' | b')' | b'}' | b'<' | b'>') || c.is_ascii_whitespace()
}

/// What the user is completing after `EXT:`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ExtCompletion {
    /// Typing the extension key; `prefix` is what was typed after `EXT:`.
    ExtensionKey {
        /// Typed key prefix.
        prefix: String,
        /// Byte offset in the input where the prefix starts.
        start: usize,
    },
    /// Typing a path after `EXT:ext_key/`; `prefix` is the path typed so far.
    Path {
        /// The extension key already typed.
        ext_key: String,
        /// Typed path prefix (may contain `/`).
        prefix: String,
        /// Byte offset in the input where the path prefix starts.
        start: usize,
    },
}

/// Given the text before the cursor, says whether an extension key or a path is being completed.
pub fn completion_context(before_cursor: &str) -> Option<ExtCompletion> {
    let b = before_cursor.as_bytes();
    let tok_start = b.iter().rposition(|&c| is_stop(c)).map_or(0, |p| p + 1);
    let token = &before_cursor[tok_start..];
    let at = token.rfind("EXT:")?;
    if at > 0 && is_word(token.as_bytes()[at - 1]) {
        return None;
    }
    let rest_start = tok_start + at + 4;
    let rest = &before_cursor[rest_start..];
    match rest.find('/') {
        None if rest.bytes().all(is_key) => Some(ExtCompletion::ExtensionKey {
            prefix: rest.to_string(),
            start: rest_start,
        }),
        Some(slash) if slash > 0 && rest.as_bytes()[..slash].iter().all(|&c| is_key(c)) => {
            let prefix = &rest[slash + 1..];
            // A `:` after the path means a label key (`LLL:`) or other syntax, not a path.
            if prefix.contains(':') {
                return None;
            }
            Some(ExtCompletion::Path {
                ext_key: rest[..slash].to_string(),
                prefix: prefix.to_string(),
                start: rest_start + slash + 1,
            })
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn slices<'a>(t: &'a str, r: &ExtRef) -> (&'a str, &'a str, &'a str) {
        (
            &t[r.range.clone()],
            &t[r.ext_key.clone()],
            &t[r.path.clone()],
        )
    }

    #[test]
    fn xc1_simple_and_stops() {
        for (t, whole) in [
            (
                "a = 'EXT:my_ext/Resources/x.html'",
                "EXT:my_ext/Resources/x.html",
            ),
            ("a = \"EXT:my_ext/R/x.html\" b", "EXT:my_ext/R/x.html"),
            ("url(EXT:my_ext/R/x.png)", "EXT:my_ext/R/x.png"),
            ("{EXT:my_ext/R/x}", "EXT:my_ext/R/x"),
            ("<f:image src=EXT:my_ext/R/x.png>", "EXT:my_ext/R/x.png"),
            ("path: EXT:my_ext/R/x.yaml\nnext", "EXT:my_ext/R/x.yaml"),
        ] {
            let r = find_ext_refs(t);
            assert_eq!(r.len(), 1, "{t}");
            assert_eq!(&t[r[0].range.clone()], whole);
        }
    }

    #[test]
    fn xc1_parts() {
        let t = "x EXT:my-ext/Configuration/A/b.php";
        let r = find_ext_refs(t);
        assert_eq!(
            slices(t, &r[0]),
            (
                "EXT:my-ext/Configuration/A/b.php",
                "my-ext",
                "Configuration/A/b.php"
            )
        );
        assert_eq!(r[0].prefix, RefPrefix::None);
    }

    #[test]
    fn xc1_typoscript_import_php_fluid_yaml() {
        let t = "@import 'EXT:a/Configuration/TS/*.typoscript'\n\
                 <INCLUDE_TYPOSCRIPT: source=\"FILE:EXT:b/c.ts\">\n\
                 $x = 'EXT:c/Classes/X.php';\n\
                 <f:render partial=\"EXT:d/P\" />\n\
                 icon: EXT:e/Icons/i.svg\n";
        let r = find_ext_refs(t);
        let keys: Vec<&str> = r.iter().map(|x| &t[x.ext_key.clone()]).collect();
        assert_eq!(keys, vec!["a", "b", "c", "d", "e"]);
        assert_eq!(
            &t[r[0].range.clone()],
            "EXT:a/Configuration/TS/*.typoscript"
        );
        assert_eq!(r[1].prefix, RefPrefix::File);
        assert_eq!(&t[r[1].range.clone()], "EXT:b/c.ts");
    }

    #[test]
    fn xc1_lll_reported_once_with_flag() {
        let t = "'LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:title'";
        let r = find_ext_refs(t);
        assert_eq!(r.len(), 1);
        assert_eq!(r[0].prefix, RefPrefix::Lll);
        assert_eq!(
            &t[r[0].range.clone()],
            "EXT:my_ext/Resources/Private/Language/locallang.xlf"
        );
        assert_eq!(&t[r[0].ext_key.clone()], "my_ext");
    }

    #[test]
    fn xc1_not_a_reference() {
        assert!(find_ext_refs("NEXT:foo/bar PREEXT:x/y").is_empty());
        assert!(find_ext_refs("EXT:").is_empty());
        assert!(find_ext_refs("EXT:/x").is_empty());
        assert!(find_ext_refs("").is_empty());
    }

    #[test]
    fn xc1_no_path_and_unicode() {
        let t = "é EXT:key é";
        let r = find_ext_refs(t);
        assert_eq!(r.len(), 1);
        assert_eq!(slices(t, &r[0]), ("EXT:key", "key", ""));
        let t2 = "é 'EXT:k/日本.html' é";
        let r2 = find_ext_refs(t2);
        assert_eq!(&t2[r2[0].path.clone()], "日本.html");
    }

    #[test]
    fn ts8_key_completion() {
        assert_eq!(
            completion_context("path = EXT:my_"),
            Some(ExtCompletion::ExtensionKey {
                prefix: "my_".into(),
                start: 11
            })
        );
        assert_eq!(
            completion_context("'EXT:"),
            Some(ExtCompletion::ExtensionKey {
                prefix: "".into(),
                start: 5
            })
        );
        assert_eq!(
            completion_context("source=\"FILE:EXT:ab"),
            Some(ExtCompletion::ExtensionKey {
                prefix: "ab".into(),
                start: 17
            })
        );
    }

    #[test]
    fn ts8_path_completion() {
        assert_eq!(
            completion_context("@import 'EXT:my_ext/Config/"),
            Some(ExtCompletion::Path {
                ext_key: "my_ext".into(),
                prefix: "Config/".into(),
                start: 20
            })
        );
        assert_eq!(
            completion_context("'EXT:k/"),
            Some(ExtCompletion::Path {
                ext_key: "k".into(),
                prefix: "".into(),
                start: 7
            })
        );
    }

    #[test]
    fn ts8_none() {
        assert_eq!(completion_context("foo bar"), None);
        assert_eq!(completion_context("'EXT:k/a.html' x"), None);
        assert_eq!(completion_context("'EXT:k/a.html'"), None);
        assert_eq!(completion_context(""), None);
        assert_eq!(completion_context("LLL:EXT:k/a.xlf:ti"), None);
    }
}
