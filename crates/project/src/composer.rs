//! FN-1: parse an extension `composer.json` text.

/// One `autoload.psr-4` mapping (one entry per directory when the value is an array).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Psr4Namespace {
    /// Namespace prefix, for example `Vendor\Ext\`.
    pub prefix: String,
    /// Directory relative to the extension root, for example `Classes/`.
    pub dir: String,
}

/// What FN-1 needs from a `composer.json`.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct ComposerInfo {
    /// `name`, for example `vendor/ext`.
    pub name: Option<String>,
    /// `type`, for example `typo3-cms-extension`.
    pub package_type: Option<String>,
    /// `extra.typo3/cms.extension-key`.
    pub extension_key: Option<String>,
    /// `autoload.psr-4` mappings, in file order.
    pub psr4: Vec<Psr4Namespace>,
    /// Raw constraint of `require.typo3/cms-core`.
    pub core_constraint: Option<String>,
    /// TYPO3 majors allowed by the core constraint, sorted, without duplicates.
    pub supported_majors: Vec<u32>,
}

impl ComposerInfo {
    /// True when `type` is `typo3-cms-extension`.
    pub fn is_typo3_extension(&self) -> bool {
        self.package_type.as_deref() == Some("typo3-cms-extension")
    }
}

/// Parses a `composer.json` text. Returns `Err` with a message when it is not a JSON object.
pub fn parse_composer(text: &str) -> Result<ComposerInfo, String> {
    use serde_json::Value;
    let v: Value = serde_json::from_str(text).map_err(|e| e.to_string())?;
    let obj = v.as_object().ok_or("composer.json is not a JSON object")?;
    let str_of = |v: Option<&Value>| v.and_then(Value::as_str).map(str::to_string);
    let mut info = ComposerInfo {
        name: str_of(obj.get("name")),
        package_type: str_of(obj.get("type")),
        extension_key: str_of(
            obj.get("extra")
                .and_then(|e| e.get("typo3/cms"))
                .and_then(|t| t.get("extension-key")),
        ),
        core_constraint: str_of(obj.get("require").and_then(|r| r.get("typo3/cms-core"))),
        ..Default::default()
    };
    if let Some(map) = obj
        .get("autoload")
        .and_then(|a| a.get("psr-4"))
        .and_then(Value::as_object)
    {
        for (prefix, dirs) in map {
            let dirs: Vec<&str> = match dirs {
                Value::String(d) => vec![d.as_str()],
                Value::Array(a) => a.iter().filter_map(Value::as_str).collect(),
                _ => vec![],
            };
            for dir in dirs {
                info.psr4.push(Psr4Namespace {
                    prefix: prefix.clone(),
                    dir: dir.to_string(),
                });
            }
        }
    }
    if let Some(c) = &info.core_constraint {
        info.supported_majors = majors_from_constraint(c);
    }
    Ok(info)
}

/// True when the text is a `composer.json` of type `typo3-cms-extension`.
/// Invalid JSON gives false. `ext_emconf.php` is never consulted.
pub fn is_typo3_extension(text: &str) -> bool {
    parse_composer(text).is_ok_and(|i| i.is_typo3_extension())
}

/// Extracts the TYPO3 majors a Composer constraint allows.
///
/// Handles `^13`, `^13.4`, `~13.4`, `13.*`, `13.4.0`, `>=13 <15`, `>=13.4 <=14.3`,
/// `13.4 - 14.3` and alternatives separated by `||` or `|`.
/// shortcut: an open upper bound (`>=13`) stops at major 14, raise `OPEN_MAX` when TYPO3 15 ships.
pub fn majors_from_constraint(constraint: &str) -> Vec<u32> {
    const OPEN_MAX: u32 = 14;
    let mut out = Vec::new();
    for alt in constraint.split("||").flat_map(|a| a.split('|')) {
        let toks: Vec<&str> = alt
            .split(|c: char| c.is_whitespace() || c == ',')
            .filter(|t| !t.is_empty())
            .collect();
        let (mut lo, mut hi): (Option<u32>, Option<u32>) = (None, None);
        let mut open = false;
        let mut i = 0;
        while i < toks.len() {
            let t = toks[i];
            i += 1;
            if t == "-" {
                if let Some(m) = toks.get(i).and_then(|n| leading_major(n)) {
                    hi = Some(m);
                }
                i += 1;
            } else if let Some(r) = t.strip_prefix("<=") {
                hi = leading_major(r);
            } else if let Some(r) = t.strip_prefix('<') {
                hi = leading_major(r).map(|m| m.saturating_sub(1));
            } else if let Some(r) = t.strip_prefix(">=").or_else(|| t.strip_prefix('>')) {
                lo = leading_major(r);
                open = true;
            } else if let Some(m) = leading_major(t.trim_start_matches(['^', '~', '='])) {
                lo = Some(m);
                if hi.is_none() {
                    hi = Some(m);
                }
            }
        }
        if let Some(l) = lo {
            let h = hi.unwrap_or(if open { OPEN_MAX.max(l) } else { l });
            // shortcut: a range wider than 20 majors is clamped, constraints that wide are not real.
            out.extend(l..=h.clamp(l, l.saturating_add(20)));
        }
    }
    out.sort_unstable();
    out.dedup();
    out
}

/// Parses the leading digits of `13.4.*` as the major `13`.
fn leading_major(s: &str) -> Option<u32> {
    let digits: String = s.chars().take_while(char::is_ascii_digit).collect();
    digits.parse().ok()
}

#[cfg(test)]
mod tests {
    use super::*;

    const EXT: &str = r#"{
      "name": "acme/my-ext",
      "type": "typo3-cms-extension",
      "require": {"typo3/cms-core": "^13.4 || ^14.3", "php": "^8.2"},
      "autoload": {"psr-4": {"Acme\\MyExt\\": "Classes/", "Acme\\Multi\\": ["A/", "B/"]}},
      "extra": {"typo3/cms": {"extension-key": "my_ext"}}
    }"#;

    #[test]
    fn fn1_parses_extension() {
        let i = parse_composer(EXT).unwrap();
        assert_eq!(i.name.as_deref(), Some("acme/my-ext"));
        assert!(i.is_typo3_extension());
        assert_eq!(i.extension_key.as_deref(), Some("my_ext"));
        assert_eq!(i.supported_majors, vec![13, 14]);
        assert_eq!(i.core_constraint.as_deref(), Some("^13.4 || ^14.3"));
    }

    #[test]
    fn fn1_psr4_string_and_array() {
        let i = parse_composer(EXT).unwrap();
        let got: Vec<(&str, &str)> = i
            .psr4
            .iter()
            .map(|p| (p.prefix.as_str(), p.dir.as_str()))
            .collect();
        assert_eq!(
            got,
            vec![
                ("Acme\\MyExt\\", "Classes/"),
                ("Acme\\Multi\\", "A/"),
                ("Acme\\Multi\\", "B/")
            ]
        );
    }

    #[test]
    fn fn1_is_extension_decision() {
        assert!(is_typo3_extension(EXT));
        assert!(!is_typo3_extension(r#"{"name":"a/b","type":"library"}"#));
        assert!(!is_typo3_extension(r#"{"name":"a/b"}"#));
        assert!(!is_typo3_extension("not json"));
        assert!(!is_typo3_extension("[]"));
    }

    #[test]
    fn fn1_extension_without_emconf_or_key() {
        let i = parse_composer(r#"{"type":"typo3-cms-extension"}"#).unwrap();
        assert!(i.is_typo3_extension());
        assert_eq!(i.extension_key, None);
        assert!(i.supported_majors.is_empty());
    }

    #[test]
    fn fn1_wrong_shapes_do_not_fail() {
        let i = parse_composer(
            r#"{"name":1,"type":[],"require":"x","autoload":{"psr-4":5},"extra":{"typo3/cms":3}}"#,
        )
        .unwrap();
        assert_eq!(i, ComposerInfo::default());
        assert!(parse_composer("{").is_err());
        assert!(parse_composer("[]").is_err());
    }

    #[test]
    fn fn1_constraints() {
        assert_eq!(majors_from_constraint("^13"), vec![13]);
        assert_eq!(majors_from_constraint("^14.3"), vec![14]);
        assert_eq!(majors_from_constraint("~13.4.0"), vec![13]);
        assert_eq!(majors_from_constraint("13.*"), vec![13]);
        assert_eq!(majors_from_constraint("^13.4 || ^14.3"), vec![13, 14]);
        assert_eq!(majors_from_constraint("^13.4 | ^14.3"), vec![13, 14]);
        assert_eq!(majors_from_constraint(">=13.4 <15"), vec![13, 14]);
        assert_eq!(majors_from_constraint(">=13.4, <=14.3"), vec![13, 14]);
        assert_eq!(majors_from_constraint("13.4 - 14.3"), vec![13, 14]);
        assert_eq!(majors_from_constraint(">=13"), vec![13, 14]);
        assert_eq!(majors_from_constraint("*"), Vec::<u32>::new());
        assert_eq!(majors_from_constraint(""), Vec::<u32>::new());
        assert_eq!(majors_from_constraint("^13 ||"), vec![13]);
    }
}
