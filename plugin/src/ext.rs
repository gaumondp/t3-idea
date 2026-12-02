//! XC-1: `EXT:key/path` references resolved against the extensions of the open project.

use openidea_plugin::host::{self, Project};

use crate::index;
use openidea_plugin::language_features::{Document, DocumentLink};
use openidea_plugin::{Error, Location, Position, Range, text};
use t3idea_project::extref::find_ext_refs;
use t3idea_project::resolver::ExtensionMap;

/// Extension map of the project: one entry per `composer.json` that declares a TYPO3 extension.
pub fn load_extensions(project: &Project) -> Result<ExtensionMap, Error> {
    let mut map = ExtensionMap::new();
    for path in index::find(project, "**/composer.json", 2000) {
        let Some(root) = path.strip_suffix("/composer.json") else {
            continue;
        };
        if let Ok(json) = project.read_file(&path) {
            map.add_composer(&json, root);
        }
    }
    Ok(map)
}

/// Extension map cached per project root and `Project::generation` (API 1.18). An editor call
/// gets the cached map, possibly stale, or `NotFound` before the first build (see `index`).
pub fn cached_extensions(project: &Project) -> Result<ExtensionMap, Error> {
    index::cached("extensions", project, |p| load_extensions(p).ok())
        .map(|m| (*m).clone())
        .ok_or_else(|| Error::NotFound("the extension index is not built yet".into()))
}

/// Clickable links for every resolvable `EXT:` reference in a document.
pub fn document_links(map: &ExtensionMap, doc: &Document) -> Vec<DocumentLink> {
    find_ext_refs(&doc.text)
        .into_iter()
        .filter_map(|r| {
            let whole = r.range;
            let target = map.resolve(&doc.text[whole.clone()])?;
            Some(DocumentLink {
                range: Range {
                    start: text::position(&doc.text, whole.start),
                    end: text::position(&doc.text, whole.end),
                },
                target,
            })
        })
        .collect()
}

/// TS-9 / XC-1: where Go to Declaration on an `EXT:` reference leads (the start of the target file).
pub fn definition_at(doc: &Document, at: Position) -> Vec<Location> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(reference) = find_ext_refs(&doc.text)
        .into_iter()
        .find(|r| r.range.contains(&offset) || r.range.end == offset)
    else {
        return Vec::new();
    };
    let Some(project) = host::project_of(&doc.path) else {
        return Vec::new();
    };
    let Ok(map) = cached_extensions(&project) else {
        return Vec::new();
    };
    map.resolve(&doc.text[reference.range])
        .map(|path| Location {
            path,
            range: Range::default(),
        })
        .into_iter()
        .collect()
}

/// Links for a document of the open project; empty when the document is in no project.
pub fn links_for(doc: &Document) -> Vec<DocumentLink> {
    let Some(project) = host::project_of(&doc.path) else {
        return Vec::new();
    };
    match cached_extensions(&project) {
        Ok(map) => document_links(&map, doc),
        Err(_) => Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    const COMPOSER: &str = r#"{"name":"v/my-ext","type":"typo3-cms-extension","extra":{"typo3/cms":{"extension-key":"my_ext"}}}"#;

    fn doc(text: &str) -> Document {
        Document {
            path: "/p/site/a.typoscript".into(),
            language: "typoscript".into(),
            version: 1,
            text: text.into(),
        }
    }

    #[test]
    fn xc1_reference_becomes_a_link_to_the_resolved_path() {
        let mut map = ExtensionMap::new();
        map.add_composer(COMPOSER, "/p/packages/my_ext");
        let links = document_links(
            &map,
            &doc("@import 'EXT:my_ext/Configuration/x.typoscript'\n"),
        );
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].target,
            "/p/packages/my_ext/Configuration/x.typoscript"
        );
        assert_eq!(
            links[0].range.start,
            Position {
                line: 0,
                character: 9
            }
        );
        assert_eq!(
            links[0].range.end,
            Position {
                line: 0,
                character: 46
            }
        );
    }

    #[test]
    fn ts9_definition_on_an_ext_reference_goes_to_the_resolved_file() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/my_ext/composer.json", COMPOSER);
        let d = doc("@import 'EXT:my_ext/Configuration/x.typoscript'\n");
        let at = Position {
            line: 0,
            character: 20,
        };
        let got = definition_at(&d, at);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, "/p/packages/my_ext/Configuration/x.typoscript");
        assert_eq!(got[0].range, Range::default());
        assert!(
            definition_at(
                &d,
                Position {
                    line: 0,
                    character: 3
                }
            )
            .is_empty()
        );
    }

    #[test]
    fn fn3_extensions_are_cached_per_generation() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/my_ext/composer.json", COMPOSER);
        let project = host::project_of("/p/a.typoscript").expect("project");
        assert_eq!(cached_extensions(&project).unwrap().keys(), ["my_ext"]);
        mock.add_file(
            "/p/packages/other/composer.json",
            &COMPOSER.replace("my_ext", "other"),
        );
        assert_eq!(
            cached_extensions(&project).unwrap().keys(),
            ["my_ext"],
            "same generation: cached"
        );
        mock.bump_project_generation("/p");
        let fresh = host::project_of("/p/a.typoscript").expect("project");
        assert_eq!(
            cached_extensions(&fresh).unwrap().keys(),
            ["my_ext", "other"],
            "new generation: rebuilt"
        );
    }

    #[test]
    fn xc1_unknown_extension_gives_no_link() {
        let map = ExtensionMap::new();
        assert!(document_links(&map, &doc("a = EXT:nope/x.html\n")).is_empty());
    }

    #[test]
    fn fn1_extensions_are_read_from_the_project_composer_files() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/my_ext/composer.json", COMPOSER);
        mock.add_file("/p/composer.json", r#"{"name":"v/root","type":"project"}"#);
        let project = host::project_of("/p/site/a.typoscript").expect("project");
        let map = load_extensions(&project).unwrap();
        assert_eq!(map.keys(), ["my_ext"]);
        assert_eq!(map.root_of("my_ext"), Some("/p/packages/my_ext"));
    }

    #[test]
    fn xc1_links_for_a_document_use_the_project_of_its_path() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/my_ext/composer.json", COMPOSER);
        let links = links_for(&doc("x = EXT:my_ext/Resources/Private/T.html\n"));
        assert_eq!(links.len(), 1, "{links:?}");
        assert_eq!(
            links[0].target,
            "/p/packages/my_ext/Resources/Private/T.html"
        );
        assert!(
            links_for(&Document {
                path: "/elsewhere/a.txt".into(),
                ..doc("EXT:my_ext/a")
            })
            .is_empty()
        );
    }
}
