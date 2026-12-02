//! CF-1 / CF-2: pure text checks over PHP files. Not a PHP parser.
//!
//! The scanner understands `//`, `#`, `/* */` comments and `'...'`/`"..."` strings, so a
//! match inside a string or a comment is ignored (except `@inject`, which lives in comments).
//! No check ever reports a missing `ext_emconf.php` or a missing RST `Documentation/` folder (CF-2):
//! see [`ALL_CODES`], which lists every code this module can emit.
//! shortcut: heredoc/nowdoc bodies are scanned as code; upgrade with a real tokenizer if that gives false hits.

use std::ops::Range;

/// Stable code of a finding.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CheckCode {
    /// `$GLOBALS['TSFE']` access.
    TsfeGlobals,
    /// `@inject` docblock annotation.
    InjectAnnotation,
    /// `ObjectManager` usage.
    ObjectManager,
    /// No `declare(strict_types=1);` at the top.
    MissingStrictTypes,
    /// `$GLOBALS['TCA']` assignment in a base TCA file.
    TcaGlobalsBase,
    /// Extbase doc annotation (`@Validate`, `@IgnoreValidation`, `@Lazy`, `@Cascade`).
    ExtbaseAnnotation,
    /// Backend module registered under a parent renamed in TYPO3 14.
    ModuleParent,
}

impl CheckCode {
    /// Stable string code.
    pub fn as_str(self) -> &'static str {
        match self {
            CheckCode::TsfeGlobals => "T3-TSFE-GLOBALS",
            CheckCode::InjectAnnotation => "T3-INJECT-ANNOTATION",
            CheckCode::ObjectManager => "T3-OBJECT-MANAGER",
            CheckCode::MissingStrictTypes => "T3-STRICT-TYPES",
            CheckCode::TcaGlobalsBase => "T3-TCA-GLOBALS-BASE",
            CheckCode::ExtbaseAnnotation => "T3-EXTBASE-ANNOTATION",
            CheckCode::ModuleParent => "T3-MODULE-PARENT",
        }
    }

    /// TYPO3 majors for which the check applies.
    pub fn applies_to(self) -> &'static [u32] {
        match self {
            CheckCode::TcaGlobalsBase | CheckCode::ExtbaseAnnotation | CheckCode::ModuleParent => {
                &[14]
            }
            _ => &[13, 14],
        }
    }
}

/// Every code this module can emit (used to prove CF-2: no file-presence check exists).
pub const ALL_CODES: [CheckCode; 7] = [
    CheckCode::TsfeGlobals,
    CheckCode::InjectAnnotation,
    CheckCode::ObjectManager,
    CheckCode::MissingStrictTypes,
    CheckCode::TcaGlobalsBase,
    CheckCode::ExtbaseAnnotation,
    CheckCode::ModuleParent,
];

/// One finding.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Finding {
    /// What was found.
    pub code: CheckCode,
    /// Byte range of the offending text.
    pub range: Range<usize>,
    /// TYPO3 majors for which this finding applies.
    pub applies_to: &'static [u32],
    /// Short English message.
    pub message: &'static str,
}

/// Runs all checks on a PHP file text and keeps findings that apply to `target_major`.
pub fn check_php(text: &str, target_major: u32) -> Vec<Finding> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut names: Vec<Range<usize>> = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let next = b.get(i + 1).copied();
        match b[i] {
            b'/' if next == Some(b'/') => i = line_end(b, i),
            b'#' if next != Some(b'[') => i = line_end(b, i),
            b'/' if next == Some(b'*') => {
                let end = find(b, i + 2, b"*/").unwrap_or(b.len());
                let mut j = i + 2;
                while let Some(p) = find(&b[..end], j, b"@inject") {
                    let after = b.get(p + 7).copied();
                    if !(p > 0 && is_word(b[p - 1])) && !after.is_some_and(is_word) {
                        out.push(finding(CheckCode::InjectAnnotation, p..p + 7));
                    }
                    j = p + 7;
                }
                i = (end + 2).min(b.len());
            }
            q @ (b'\'' | b'"') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
            }
            b'$' if b[i..].starts_with(b"$GLOBALS") => match tsfe_end(b, i + 8) {
                Some(end) => {
                    out.push(finding(CheckCode::TsfeGlobals, i..end));
                    i = end;
                }
                None => i += 8,
            },
            c if c.is_ascii_alphabetic() || c == b'_' || c == b'\\' => {
                let len = b[i..]
                    .iter()
                    .take_while(|&&c| is_word(c) || c == b'\\')
                    .count();
                names.push(i..i + len);
                i += len;
            }
            _ => i += 1,
        }
    }
    object_manager(text, &names, &mut out);
    if let Some(r) = missing_strict_types(b) {
        out.push(finding(CheckCode::MissingStrictTypes, r));
    }
    out.sort_by_key(|f| f.range.start);
    out.retain(|f| f.applies_to.contains(&target_major));
    out
}

/// Path based checks (TYPO3 14 removals) for one file of an extension.
///
/// Input: `rel`, the path relative to the extension root (`Configuration/TCA/pages.php`),
/// the file `text` and the target major. Output: findings that apply to `target_major`,
/// sorted by position. Base TCA files, `Classes/**/*.php` and `Configuration/Backend/Modules.php`
/// are the only files looked at; any other path gives nothing.
pub fn check_path(rel: &str, text: &str, target_major: u32) -> Vec<Finding> {
    let tca = rel.starts_with("Configuration/TCA/")
        && !rel["Configuration/TCA/".len()..].contains('/')
        && rel.ends_with(".php");
    let classes = rel.starts_with("Classes/") && rel.ends_with(".php");
    let module = rel == "Configuration/Backend/Modules.php";
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() && (tca || classes || module) {
        let next = b.get(i + 1).copied();
        match b[i] {
            b'/' if next == Some(b'/') => i = line_end(b, i),
            b'#' if next != Some(b'[') => i = line_end(b, i),
            b'/' if next == Some(b'*') => {
                let end = find(b, i + 2, b"*/").unwrap_or(b.len());
                if classes {
                    annotations(text, i + 2..end, &mut out);
                }
                i = (end + 2).min(b.len());
            }
            q @ (b'\'' | b'"') => {
                let start = i;
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
                i += 1;
                if module
                    && b.get(start + 1..i - 1) == Some(b"parent")
                    && let Some(end) = removed_parent(b, i)
                {
                    out.push(finding(CheckCode::ModuleParent, start..end));
                }
            }
            b'$' if tca && b[i..].starts_with(b"$GLOBALS") => match tca_assignment(b, i + 8) {
                Some(end) => {
                    out.push(finding(CheckCode::TcaGlobalsBase, i..end));
                    i = end;
                }
                None => i += 8,
            },
            _ => i += 1,
        }
    }
    out.retain(|f| f.applies_to.contains(&target_major));
    out
}

/// Extbase annotations inside the block comment `range`: `@Validate`, `@IgnoreValidation`,
/// `@Lazy`, `@Cascade`, optionally with the `TYPO3\CMS\Extbase\Annotation\` prefix.
fn annotations(text: &str, range: Range<usize>, out: &mut Vec<Finding>) {
    const PREFIX: &str = "TYPO3\\CMS\\Extbase\\Annotation\\";
    let b = text.as_bytes();
    for (at, _) in text[range.clone()].match_indices('@') {
        let start = range.start + at;
        if start > 0 && is_word(b[start - 1]) {
            continue;
        }
        let rest = &text[start + 1..range.end];
        let name = rest.strip_prefix(PREFIX).unwrap_or(rest);
        let skipped = rest.len() - name.len();
        let word = name.bytes().take_while(|&c| is_word(c)).count();
        if matches!(
            &name[..word],
            "Validate" | "IgnoreValidation" | "Lazy" | "Cascade"
        ) {
            out.push(finding(
                CheckCode::ExtbaseAnnotation,
                start..start + 1 + skipped + word,
            ));
        }
    }
}

/// After a string `parent` ending at `i`: matches `=> 'web'` (also `file`, `tools`), the
/// TYPO3 13 names kept as aliases in 14 (`system` is still a 14 module), and returns the end
/// of the value string.
fn removed_parent(b: &[u8], i: usize) -> Option<usize> {
    let mut i = skip_ws(b, i);
    if !b[i..].starts_with(b"=>") {
        return None;
    }
    i = skip_ws(b, i + 2);
    let q = *b.get(i).filter(|&&c| c == b'\'' || c == b'"')?;
    let end = i + 1 + b[i + 1..].iter().position(|&c| c == q)?;
    matches!(&b[i + 1..end], b"web" | b"file" | b"tools").then_some(end + 1)
}

/// After `$GLOBALS`: matches `['TCA']` plus further `[...]` keys followed by an assignment
/// (`=`, `.=`, `+=`; not `==` or `=>`). Returns the end of the last `]`.
fn tca_assignment(b: &[u8], i: usize) -> Option<usize> {
    let i = skip_ws(b, i);
    let key = b.get(i..)?;
    let quoted = key.len() >= 7
        && matches!(key[0], b'[')
        && matches!(key[1], b'\'' | b'"')
        && &key[2..5] == b"TCA"
        && key[5] == key[1]
        && key[6] == b']';
    if !quoted {
        return None;
    }
    let mut end = i + 7;
    loop {
        let j = skip_ws(b, end);
        if b.get(j) != Some(&b'[') {
            break;
        }
        end = skip_brackets(b, j)?;
    }
    let mut j = skip_ws(b, end);
    if matches!(b.get(j), Some(b'.' | b'+')) {
        j += 1;
    }
    (b.get(j) == Some(&b'=') && !matches!(b.get(j + 1), Some(b'=' | b'>'))).then_some(end)
}

/// End offset after the bracket pair opening at `i`, strings inside skipped.
fn skip_brackets(b: &[u8], mut i: usize) -> Option<usize> {
    let mut depth = 0usize;
    while i < b.len() {
        match b[i] {
            b'[' => depth += 1,
            b']' => {
                depth -= 1;
                if depth == 0 {
                    return Some(i + 1);
                }
            }
            q @ (b'\'' | b'"') => {
                i += 1;
                while i < b.len() && b[i] != q {
                    i += if b[i] == b'\\' { 2 } else { 1 };
                }
            }
            _ => {}
        }
        i += 1;
    }
    None
}

fn finding(code: CheckCode, range: Range<usize>) -> Finding {
    let message = match code {
        CheckCode::TsfeGlobals => {
            "$GLOBALS['TSFE'] is removed in TYPO3 14; use the request attributes"
        }
        CheckCode::InjectAnnotation => "@inject is not supported; use constructor injection",
        CheckCode::ObjectManager => {
            "ObjectManager is removed; use constructor injection or GeneralUtility::makeInstance()"
        }
        CheckCode::MissingStrictTypes => "Add declare(strict_types=1); after the opening tag",
        CheckCode::TcaGlobalsBase => {
            "Base TCA files return an array in TYPO3 14; assign to $GLOBALS['TCA'] only in Configuration/TCA/Overrides"
        }
        CheckCode::ExtbaseAnnotation => {
            "Extbase doc annotations are removed in TYPO3 14; use the matching PHP attribute"
        }
        CheckCode::ModuleParent => {
            "This module parent is renamed in TYPO3 14 (the old name is an alias); use content, media, admin or system"
        }
    };
    Finding {
        code,
        range,
        applies_to: code.applies_to(),
        message,
    }
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn line_end(b: &[u8], from: usize) -> usize {
    b[from..]
        .iter()
        .position(|&c| c == b'\n')
        .map_or(b.len(), |p| from + p)
}

fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    b.get(from..)?
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| from + p)
}

fn skip_ws(b: &[u8], mut i: usize) -> usize {
    while b.get(i).is_some_and(u8::is_ascii_whitespace) {
        i += 1;
    }
    i
}

/// Skips whitespace and comments (but not `#[` attributes).
fn skip_ws_comments(b: &[u8], mut i: usize) -> usize {
    loop {
        i = skip_ws(b, i);
        match (b.get(i), b.get(i + 1)) {
            (Some(b'/'), Some(b'/')) => i = line_end(b, i),
            (Some(b'#'), n) if n != Some(&b'[') => i = line_end(b, i),
            (Some(b'/'), Some(b'*')) => i = find(b, i + 2, b"*/").map_or(b.len(), |p| p + 2),
            _ => return i,
        }
    }
}

/// Matches `['TSFE']` or `["TSFE"]` (spaces allowed) at `i`; returns the end offset.
fn tsfe_end(b: &[u8], i: usize) -> Option<usize> {
    let mut i = skip_ws(b, i);
    if b.get(i) != Some(&b'[') {
        return None;
    }
    i = skip_ws(b, i + 1);
    let q = *b.get(i).filter(|&&c| c == b'\'' || c == b'"')?;
    if !b[i + 1..].starts_with(b"TSFE") || b.get(i + 5) != Some(&q) {
        return None;
    }
    i = skip_ws(b, i + 6);
    (b.get(i) == Some(&b']')).then_some(i + 1)
}

/// Reports `ObjectManager`/`ObjectManagerInterface` names. A qualified name counts when it
/// lives under `Extbase\Object\`; an unqualified one counts unless the file imports a
/// same-named class from another namespace (for example Doctrine).
fn object_manager(text: &str, names: &[Range<usize>], out: &mut Vec<Finding>) {
    let last = |r: &Range<usize>| text[r.clone()].rsplit('\\').next().unwrap_or("");
    let is_om = |r: &Range<usize>| matches!(last(r), "ObjectManager" | "ObjectManagerInterface");
    let extbase = |r: &Range<usize>| text[r.clone()].contains("Extbase\\Object\\");
    let foreign = names
        .iter()
        .any(|r| is_om(r) && text[r.clone()].contains('\\') && !extbase(r));
    for r in names.iter().filter(|r| is_om(r)) {
        let qualified = text[(*r).clone()].contains('\\');
        if (qualified && extbase(r)) || (!qualified && !foreign) {
            out.push(finding(CheckCode::ObjectManager, r.clone()));
        }
    }
}

/// Returns the `<?php` tag range when the file starts with PHP code but no `declare(strict_types=1)`.
fn missing_strict_types(b: &[u8]) -> Option<Range<usize>> {
    let start = if b.starts_with(&[0xEF, 0xBB, 0xBF]) {
        3
    } else {
        0
    };
    let tag = start..start + 5;
    if !b.get(tag.clone())?.eq_ignore_ascii_case(b"<?php")
        || !b.get(tag.end).is_none_or(u8::is_ascii_whitespace)
    {
        return None;
    }
    let i = skip_ws_comments(b, tag.end);
    if i >= b.len() {
        return None;
    }
    let ok = b
        .get(i..i + 7)
        .is_some_and(|d| d.eq_ignore_ascii_case(b"declare"))
        && {
            let j = skip_ws(b, i + 7);
            b.get(j) == Some(&b'(')
                && find(b, j, b")").is_some_and(|close| {
                    b[j + 1..close].split(|&c| c == b',').any(|d| {
                        let d: Vec<u8> = d
                            .iter()
                            .copied()
                            .filter(|c| !c.is_ascii_whitespace())
                            .collect();
                        d == b"strict_types=1"
                    })
                })
        };
    (!ok).then_some(tag)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn codes(t: &str) -> Vec<(&'static str, String)> {
        check_php(t, 13)
            .iter()
            .map(|f| (f.code.as_str(), t[f.range.clone()].to_string()))
            .collect()
    }

    const OK: &str = "<?php\n\ndeclare(strict_types=1);\n\nnamespace A;\n";

    #[test]
    fn cf1_tsfe() {
        let t = format!("{OK}$a = $GLOBALS['TSFE']->id; $b = $GLOBALS[\"TSFE\"];");
        assert_eq!(
            codes(&t),
            vec![
                ("T3-TSFE-GLOBALS", "$GLOBALS['TSFE']".into()),
                ("T3-TSFE-GLOBALS", "$GLOBALS[\"TSFE\"]".into())
            ]
        );
    }

    #[test]
    fn cf1_tsfe_ignored_in_strings_and_comments() {
        let t = format!(
            "{OK}// $GLOBALS['TSFE']\n/* $GLOBALS['TSFE'] */ $a = \"$GLOBALS['TSFE']\"; $b = '$GLOBALS[\\'TSFE\\']';"
        );
        assert!(codes(&t).is_empty());
    }

    #[test]
    fn cf1_inject() {
        let t = format!(
            "{OK}class A {{\n /**\n  * @inject\n  * @var X\n  */\n protected $x;\n /** @injected */ }}"
        );
        assert_eq!(codes(&t), vec![("T3-INJECT-ANNOTATION", "@inject".into())]);
    }

    #[test]
    fn cf1_object_manager() {
        let t = format!(
            "{OK}use TYPO3\\CMS\\Extbase\\Object\\ObjectManager;\n$o = new ObjectManager(); $p = GeneralUtility::makeInstance(ObjectManagerInterface::class);"
        );
        let c = codes(&t);
        assert_eq!(c.len(), 3);
        assert_eq!(c[0].1, "TYPO3\\CMS\\Extbase\\Object\\ObjectManager");
        assert_eq!(c[1].1, "ObjectManager");
        assert_eq!(c[2].1, "ObjectManagerInterface");
    }

    #[test]
    fn cf1_object_manager_foreign_namespace_ignored() {
        let t = format!(
            "{OK}use Doctrine\\Persistence\\ObjectManager;\nfunction f(ObjectManager $m) {{}}"
        );
        assert!(codes(&t).is_empty());
    }

    #[test]
    fn cf1_strict_types() {
        assert!(codes(OK).is_empty());
        assert!(codes("<?php declare(strict_types = 1);").is_empty());
        assert!(codes("<?php\n// c\n/* d */\ndeclare(strict_types=1);").is_empty());
        let m = codes("<?php\nnamespace A;\n");
        assert_eq!(m, vec![("T3-STRICT-TYPES", "<?php".into())]);
        assert_eq!(codes("<?php\ndeclare(strict_types=0);").len(), 1);
        assert_eq!(codes("<?php\ndeclare(ticks=1);").len(), 1);
        assert_eq!(codes("\u{feff}<?php\nnamespace A;").len(), 1);
    }

    #[test]
    fn cf1_strict_types_skips_non_php() {
        assert!(codes("").is_empty());
        assert!(codes("plain text").is_empty());
        assert!(codes("<?php").is_empty());
    }

    #[test]
    fn cf1_applicability_fields() {
        let t = "<?php\n$GLOBALS['TSFE'];";
        let f = check_php(t, 14);
        assert!(!f.is_empty());
        for f in f {
            assert!(f.applies_to.contains(&14));
        }
        assert!(check_php(t, 12).is_empty());
    }

    fn path_codes(rel: &str, t: &str, major: u32) -> Vec<(&'static str, String)> {
        check_path(rel, t, major)
            .iter()
            .map(|f| (f.code.as_str(), t[f.range.clone()].to_string()))
            .collect()
    }

    const BASE: &str = "Configuration/TCA/tx_a_b.php";

    #[test]
    fn cf1_tca_globals_assignment_in_a_base_file() {
        let t = "<?php\n$GLOBALS['TCA']['tx_a_b']['columns']['x'] = [];\n$GLOBALS[\"TCA\"]['t'] .= 'a';\n";
        let got = path_codes(BASE, t, 14);
        assert_eq!(
            got,
            vec![
                (
                    "T3-TCA-GLOBALS-BASE",
                    "$GLOBALS['TCA']['tx_a_b']['columns']['x']".into()
                ),
                ("T3-TCA-GLOBALS-BASE", "$GLOBALS[\"TCA\"]['t']".into()),
            ]
        );
    }

    #[test]
    fn cf1_tca_globals_reads_comparisons_comments_and_overrides_are_fine() {
        let t = "<?php\n$a = $GLOBALS['TCA']['t'];\nif ($GLOBALS['TCA']['t'] == 1) {}\n// $GLOBALS['TCA']['t'] = 1;\n$s = \"$GLOBALS['TCA']['t'] = 1\";\nreturn [];\n";
        assert!(path_codes(BASE, t, 14).is_empty());
        let w = "<?php\n$GLOBALS['TCA']['t']['x'] = [];\n";
        assert!(path_codes("Configuration/TCA/Overrides/pages.php", w, 14).is_empty());
        assert!(path_codes("Classes/A.php", w, 14).is_empty());
        assert!(path_codes(BASE, w, 13).is_empty(), "only for target 14");
        assert!(path_codes("Configuration/TCA/Sub/x.php", w, 14).is_empty());
    }

    #[test]
    fn cf1_extbase_annotations_in_classes() {
        let t = "<?php\nclass A {\n /**\n  * @Validate(\"NotEmpty\")\n  * @TYPO3\\CMS\\Extbase\\Annotation\\Lazy\n  * @IgnoreValidation(\"x\")\n  * @Cascade(\"remove\")\n  */\n}\n";
        let got = path_codes("Classes/Domain/A.php", t, 14);
        let found: Vec<&str> = got.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(
            found,
            vec![
                "@Validate",
                "@TYPO3\\CMS\\Extbase\\Annotation\\Lazy",
                "@IgnoreValidation",
                "@Cascade"
            ]
        );
        assert!(got.iter().all(|(c, _)| *c == "T3-EXTBASE-ANNOTATION"));
    }

    #[test]
    fn cf1_extbase_annotations_ignore_code_other_names_and_other_files() {
        let t = "<?php\n/** @ValidateX @Lazyload foo@Validate @var Lazy */\n$a = '@Validate'; // @Lazy\n#[Validate(['validator' => 'NotEmpty'])]\n";
        assert!(path_codes("Classes/A.php", t, 14).is_empty());
        let w = "<?php\n/** @Validate */\n";
        assert!(path_codes("Classes/A.php", w, 13).is_empty());
        assert!(path_codes("Tests/A.php", w, 14).is_empty());
        assert_eq!(path_codes("Classes/Sub/Deep/A.php", w, 14).len(), 1);
    }

    #[test]
    fn cf1_module_parent_removed_values() {
        let t = "<?php\nreturn [\n 'a' => ['parent' => 'web', 'x' => 1],\n 'b' => [\"parent\" => \"tools\"],\n 'c' => ['parent'=>'file'],\n];\n";
        let got = path_codes("Configuration/Backend/Modules.php", t, 14);
        let found: Vec<&str> = got.iter().map(|(_, s)| s.as_str()).collect();
        assert_eq!(
            found,
            vec![
                "'parent' => 'web'",
                "\"parent\" => \"tools\"",
                "'parent'=>'file'",
            ]
        );
        assert!(got.iter().all(|(c, _)| *c == "T3-MODULE-PARENT"));
    }

    #[test]
    fn cf1_module_parent_new_values_comments_and_other_files_are_fine() {
        let t = "<?php\nreturn [\n 'a' => ['parent' => 'content'],\n 'b' => ['parent' => 'admin'],\n 'c' => ['parent' => 'media'],\n 'e' => ['parent' => 'system'],\n // 'parent' => 'web'\n 'd' => ['parent' => $x],\n];\n";
        assert!(path_codes("Configuration/Backend/Modules.php", t, 14).is_empty());
        let w = "<?php\nreturn ['a' => ['parent' => 'web']];\n";
        assert!(path_codes("Configuration/Backend/Modules.php", w, 13).is_empty());
        assert!(path_codes("Configuration/Backend/Routes.php", w, 14).is_empty());
        assert!(path_codes("Classes/Modules.php", w, 14).is_empty());
    }

    #[test]
    fn cf2_no_check_reports_emconf_or_documentation() {
        for c in ALL_CODES {
            let s = c.as_str().to_lowercase();
            assert!(!s.contains("emconf") && !s.contains("doc"), "{s}");
        }
        for t in [
            "",
            "<?php\ndeclare(strict_types=1);\n",
            "ext_emconf.php",
            "Documentation/",
        ] {
            for f in check_php(t, 13) {
                assert_eq!(f.code, CheckCode::MissingStrictTypes);
            }
            assert!(check_path(t, t, 14).is_empty());
        }
    }
}
