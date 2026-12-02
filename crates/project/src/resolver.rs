//! Resolver: extension key to root folder, then `EXT:` reference to a path string.

use crate::composer::parse_composer;
use crate::extref::find_ext_refs;
use std::collections::BTreeMap;

/// Extension key to root folder. Built from composer.json texts plus root paths given by the caller.
#[derive(Debug, Clone, Default)]
pub struct ExtensionMap {
    roots: BTreeMap<String, String>,
}

impl ExtensionMap {
    /// Empty map.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds an extension from its `composer.json` text and root folder.
    /// Returns the extension key when the text is a TYPO3 extension with a key, else `None` (nothing added).
    pub fn add_composer(&mut self, composer_json: &str, root: &str) -> Option<String> {
        let info = parse_composer(composer_json).ok()?;
        if !info.is_typo3_extension() {
            return None;
        }
        let key = info.extension_key?;
        self.roots
            .insert(key.clone(), root.trim_end_matches('/').to_string());
        Some(key)
    }

    /// Root folder of an extension key.
    pub fn root_of(&self, ext_key: &str) -> Option<&str> {
        self.roots.get(ext_key).map(String::as_str)
    }

    /// Known extension keys, sorted.
    pub fn keys(&self) -> Vec<&str> {
        self.roots.keys().map(String::as_str).collect()
    }

    /// Resolves `EXT:key/path` (optionally prefixed `FILE:` or `LLL:`) to `root/path`.
    /// No filesystem check: the caller verifies existence. `None` for unknown keys or non-references.
    pub fn resolve(&self, ext_ref: &str) -> Option<String> {
        let r = find_ext_refs(ext_ref).into_iter().next()?;
        let root = self.roots.get(&ext_ref[r.ext_key])?;
        let path = &ext_ref[r.path];
        Some(if path.is_empty() {
            root.clone()
        } else {
            format!("{root}/{path}")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn comp(key: &str) -> String {
        format!(
            r#"{{"name":"a/{key}","type":"typo3-cms-extension","extra":{{"typo3/cms":{{"extension-key":"{key}"}}}}}}"#
        )
    }

    fn map() -> ExtensionMap {
        let mut m = ExtensionMap::new();
        assert_eq!(
            m.add_composer(&comp("one"), "/p/site/ext/one/"),
            Some("one".into())
        );
        assert_eq!(
            m.add_composer(&comp("two"), "/p/site/ext/two"),
            Some("two".into())
        );
        m
    }

    #[test]
    fn resolves_to_root_slash_path() {
        let m = map();
        assert_eq!(
            m.resolve("EXT:one/Config/a.ts").as_deref(),
            Some("/p/site/ext/one/Config/a.ts")
        );
        assert_eq!(m.resolve("EXT:two/x").as_deref(), Some("/p/site/ext/two/x"));
        assert_eq!(m.resolve("EXT:two").as_deref(), Some("/p/site/ext/two"));
    }

    #[test]
    fn resolves_prefixes() {
        let m = map();
        assert_eq!(
            m.resolve("FILE:EXT:one/a.ts").as_deref(),
            Some("/p/site/ext/one/a.ts")
        );
        assert_eq!(
            m.resolve("LLL:EXT:one/l.xlf:key").as_deref(),
            Some("/p/site/ext/one/l.xlf")
        );
    }

    #[test]
    fn unknown_or_invalid() {
        let m = map();
        assert_eq!(m.resolve("EXT:zzz/a"), None);
        assert_eq!(m.resolve("one/a"), None);
        assert_eq!(m.resolve(""), None);
    }

    #[test]
    fn rejects_non_extensions_and_missing_key() {
        let mut m = ExtensionMap::new();
        assert_eq!(m.add_composer(r#"{"type":"library"}"#, "/r"), None);
        assert_eq!(
            m.add_composer(r#"{"type":"typo3-cms-extension"}"#, "/r"),
            None
        );
        assert_eq!(m.add_composer("{", "/r"), None);
        assert!(m.keys().is_empty());
    }

    #[test]
    fn keys_sorted_and_root_of() {
        let m = map();
        assert_eq!(m.keys(), vec!["one", "two"]);
        assert_eq!(m.root_of("one"), Some("/p/site/ext/one"));
        assert_eq!(m.root_of("x"), None);
    }
}
