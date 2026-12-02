//! Project-wide label index.

use std::collections::BTreeMap;
use std::ops::Bound;
use std::ops::Range;

use crate::Unit;

/// A label stored in the index.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct IndexedLabel {
    /// Source text.
    pub source: Option<String>,
    /// Byte range of the `id` value in its file.
    pub id_range: Range<usize>,
}

/// Labels of many files, keyed by extension key and file path inside the extension.
#[derive(Debug, Default, Clone)]
pub struct LabelIndex {
    files: BTreeMap<(String, String), BTreeMap<String, IndexedLabel>>,
}

impl LabelIndex {
    /// Creates an empty index.
    pub fn new() -> Self {
        Self::default()
    }

    /// Adds (or replaces) the default-language units of one file.
    pub fn add_file(&mut self, ext_key: &str, path: &str, units: &[Unit]) {
        let labels = units
            .iter()
            .map(|u| {
                let label = IndexedLabel {
                    source: u.source.clone(),
                    id_range: u.id_range.clone(),
                };
                (u.id.clone(), label)
            })
            .collect();
        self.files
            .insert((ext_key.to_string(), path.to_string()), labels);
    }

    fn file(&self, ext_key: &str, path: &str) -> Option<&BTreeMap<String, IndexedLabel>> {
        self.files.get(&(ext_key.to_string(), path.to_string()))
    }

    /// Finds one label.
    pub fn lookup(&self, ext_key: &str, path: &str, key: &str) -> Option<&IndexedLabel> {
        self.file(ext_key, path)?.get(key)
    }

    /// Keys starting with `prefix` (sorted) with their source text, for completion.
    pub fn keys_by_prefix(
        &self,
        ext_key: &str,
        path: &str,
        prefix: &str,
    ) -> Vec<(&str, Option<&str>)> {
        let Some(file) = self.file(ext_key, path) else {
            return Vec::new();
        };
        file.range::<str, _>((Bound::Included(prefix), Bound::Unbounded))
            .take_while(|(k, _)| k.starts_with(prefix))
            .map(|(k, l)| (k.as_str(), l.source.as_deref()))
            .collect()
    }

    /// Indexed file paths of an extension (sorted), for completion after `LLL:EXT:ext/`.
    pub fn file_paths(&self, ext_key: &str) -> Vec<&str> {
        self.files
            .keys()
            .filter(|(e, _)| e == ext_key)
            .map(|(_, p)| p.as_str())
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::parse_xlf;

    const P: &str = "Resources/Private/Language/locallang.xlf";
    const PDB: &str = "Resources/Private/Language/locallang_db.xlf";

    fn idx() -> LabelIndex {
        let a = parse_xlf(
            "<body><trans-unit id=\"form.name\"><source>Name</source></trans-unit><trans-unit id=\"form.mail\"><source>Mail</source></trans-unit><trans-unit id=\"title\"/></body>",
        );
        let b = parse_xlf("<body><trans-unit id=\"x\"><source>X</source></trans-unit></body>");
        let mut i = LabelIndex::new();
        i.add_file("ext_a", P, &a.units);
        i.add_file("ext_a", PDB, &b.units);
        i.add_file("ext_b", P, &b.units);
        i
    }

    #[test]
    fn lb3_lookup() {
        let i = idx();
        let l = i.lookup("ext_a", P, "form.name").unwrap();
        assert_eq!(l.source.as_deref(), Some("Name"));
        assert!(i.lookup("ext_a", P, "x").is_none());
        assert!(i.lookup("ext_c", "p", "x").is_none());
    }

    #[test]
    fn lb3_prefix_completion() {
        let i = idx();
        assert_eq!(
            i.keys_by_prefix("ext_a", P, "form."),
            vec![("form.mail", Some("Mail")), ("form.name", Some("Name"))]
        );
        assert_eq!(i.keys_by_prefix("ext_a", P, "").len(), 3);
        assert!(i.keys_by_prefix("ext_a", P, "zz").is_empty());
    }

    #[test]
    fn lb3_file_paths_and_replace() {
        let mut i = idx();
        assert_eq!(i.file_paths("ext_a"), vec![P, PDB]);
        i.add_file("ext_a", PDB, &[]);
        assert!(i.lookup("ext_a", PDB, "x").is_none());
    }
}
