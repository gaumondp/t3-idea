use std::collections::{BTreeMap, BTreeSet};

/// ViewHelper namespaces by prefix, as TYPO3 resolves them.
///
/// One prefix may map to several PHP namespaces (TYPO3 searches them in order).
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct Namespaces {
    map: BTreeMap<String, Vec<String>>,
}

/// PHP namespace of the Fluid standalone ViewHelpers.
pub(crate) const FLUID_VH: &str = "TYPO3Fluid\\Fluid\\ViewHelpers";

impl Namespaces {
    /// The TYPO3 defaults: `f` (Fluid standalone, then `TYPO3\CMS\Fluid`) and `core`.
    pub fn defaults() -> Self {
        let mut map = BTreeMap::new();
        map.insert(
            "f".to_string(),
            vec![
                FLUID_VH.to_string(),
                "TYPO3\\CMS\\Fluid\\ViewHelpers".to_string(),
            ],
        );
        map.insert(
            "core".to_string(),
            vec!["TYPO3\\CMS\\Core\\ViewHelpers".to_string()],
        );
        Self { map }
    }

    /// Resolve the namespaces valid in `text`.
    ///
    /// Order: defaults, then `extra` (`(prefix, php namespace)` pairs, for example
    /// from `ext_localconf.php`; a prefix repeated in `extra` collects several
    /// namespaces and replaces the default), then the declarations in the template
    /// in text order: `{namespace x=Vendor\Ext\ViewHelpers}` and
    /// `xmlns:x="http://typo3.org/ns/Vendor/Ext/ViewHelpers"`. A template
    /// declaration replaces everything known for its prefix, so the last one wins.
    /// Exception: for the default prefixes (`f`, `core`) not replaced by `extra`,
    /// the defaults stay after the declared namespace, as TYPO3 merges them
    /// (templates in the wild declare `xmlns:f` with a wrong or old URL).
    pub fn resolve(text: &str, extra: &[(&str, &str)]) -> Self {
        let mut ns = Self::defaults();
        let mut seen = BTreeSet::new();
        let mut default_prefixes: BTreeSet<String> = ns.map.keys().cloned().collect();
        for (prefix, php) in extra {
            let php = clean_ns(php);
            if php.is_empty() {
                continue;
            }
            default_prefixes.remove(*prefix);
            if seen.insert(*prefix) {
                ns.map.insert((*prefix).to_string(), vec![php]);
            } else if let Some(v) = ns.map.get_mut(*prefix) {
                v.push(php);
            }
        }
        let mut decls = declarations(text);
        decls.sort_by_key(|d| d.0);
        let defaults = Self::defaults();
        for (_, prefix, php) in decls {
            let mut list = vec![php];
            if default_prefixes.contains(&prefix) {
                list.extend(defaults.get(&prefix).iter().cloned());
            }
            ns.map.insert(prefix, list);
        }
        ns
    }

    /// PHP namespaces registered for `prefix` (empty if unknown).
    pub fn get(&self, prefix: &str) -> &[String] {
        self.map.get(prefix).map_or(&[], Vec::as_slice)
    }

    /// First prefix (alphabetical) that includes the PHP namespace `php`.
    pub(crate) fn prefix_of(&self, php: &str) -> Option<&str> {
        self.map
            .iter()
            .find(|(_, v)| v.iter().any(|n| n == php))
            .map(|(p, _)| p.as_str())
    }

    /// True if `prefix` maps to the Fluid standalone ViewHelpers.
    pub(crate) fn is_fluid(&self, prefix: &str) -> bool {
        self.get(prefix).iter().any(|n| n == FLUID_VH)
    }
}

fn clean_ns(s: &str) -> String {
    s.trim().trim_end_matches('\\').to_string()
}

fn valid_ns(s: &str) -> bool {
    !s.is_empty()
        && s.chars()
            .all(|c| c.is_alphanumeric() || c == '_' || c == '\\')
}

fn valid_prefix(s: &str) -> bool {
    !s.is_empty() && s.chars().all(|c| c.is_ascii_alphanumeric() || c == '_')
}

/// `(position, prefix, php namespace)` of every declaration in `text`.
fn declarations(text: &str) -> Vec<(usize, String, String)> {
    let mut out = Vec::new();
    for (pos, _) in text.match_indices("{namespace") {
        let rest = &text[pos + "{namespace".len()..];
        let Some(end) = rest.find('}') else { continue };
        let Some((prefix, php)) = rest[..end].split_once('=') else {
            continue;
        };
        let (prefix, php) = (prefix.trim(), clean_ns(php));
        if valid_prefix(prefix) && valid_ns(&php) && rest[..end].starts_with(char::is_whitespace) {
            out.push((pos, prefix.to_string(), php));
        }
    }
    for (pos, _) in text.match_indices("xmlns:") {
        let rest = &text[pos + "xmlns:".len()..];
        let Some((prefix, after)) = rest.split_once('=') else {
            continue;
        };
        let Some(q) = after.chars().next().filter(|c| matches!(c, '"' | '\'')) else {
            continue;
        };
        let Some(url) = after[1..].split(q).next() else {
            continue;
        };
        let Some(path) = url
            .strip_prefix("http://typo3.org/ns/")
            .or_else(|| url.strip_prefix("https://typo3.org/ns/"))
        else {
            continue;
        };
        let php = clean_ns(&path.replace('/', "\\"));
        if valid_prefix(prefix) && valid_ns(&php) {
            out.push((pos, prefix.to_string(), php));
        }
    }
    out
}
