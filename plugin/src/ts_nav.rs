//! TS-5..TS-9, FN-2, FN-3: project-wide TypoScript navigation and completion.
//!
//! A [`TsIndex`] reads every `*.typoscript` and `*.tsconfig` file of the project once and answers
//! "where is this path set" and "which keys exist under this prefix". The index is cached per
//! project root and rebuilt when `Project::generation()` changes, which needs host API 1.18
//! (`engines.openidea = "^1.18"`).
//!
//! TS-5: [`completion`] adds the hand written property reference of `ts_ref` after the project
//! keys, and [`describe_path`] feeds the hover. Object types come from `x = TEXT` assignments of
//! the index and of the open document.

// Not called yet: the coordinator wires `definition_at` and `completion` into the providers and
// removes this allow.

use std::collections::{BTreeMap, BTreeSet, HashMap};
use std::rc::Rc;

use openidea_plugin::host::{self, Project};

use crate::index;
use openidea_plugin::language_features::Document;
use openidea_plugin::providers::{CompletionItem, CompletionKind};
use openidea_plugin::{Error, Location, Position, Range, text};
use t3idea_project::extref::{ExtCompletion, completion_context};
use t3idea_project::resolver::ExtensionMap;
use t3idea_typoscript::{Entry, Operator, SourceKind, Target, at_offset, entries, parse};

use crate::services;
use crate::site_settings;
use crate::ts_ref::{self, RefEntry};

/// Most items one completion answer carries (the editor budget is 50 ms).
const MAX_ITEMS: usize = 200;
/// Most files one `find_files` call may return.
const MAX_FILES: u32 = 5000;

/// Index slot of a [`SourceKind`].
fn slot(kind: SourceKind) -> usize {
    match kind {
        SourceKind::Setup => 0,
        SourceKind::Constants => 1,
        SourceKind::TsConfig => 2,
    }
}

/// Kind of a TypoScript file from its path: `constants.typoscript` anywhere, or `constants*` under
/// `Configuration/TypoScript/`, holds constants; `.tsconfig` is TSconfig; everything else is setup.
pub fn kind_of(path: &str) -> SourceKind {
    let name = path.rsplit('/').next().unwrap_or(path);
    if path.ends_with(".tsconfig") {
        SourceKind::TsConfig
    } else if name == "constants.typoscript"
        || name == "constants.txt"
        || (path.contains("/Configuration/TypoScript/") && name.starts_with("constants"))
    {
        SourceKind::Constants
    } else {
        SourceKind::Setup
    }
}

/// Everything the project sets in TypoScript, TSconfig and constants.
#[derive(Debug, Default)]
pub struct TsIndex {
    ext: ExtensionMap,
    /// Per kind: full dotted path to every place that sets it.
    defs: [BTreeMap<String, Vec<Location>>; 3],
    /// Per kind: parent path (`""` for the top) to its child keys.
    children: [BTreeMap<String, BTreeSet<String>>; 3],
    /// Setup paths assigned a known object type (`lib.x` to `TEXT`), for the property reference.
    types: BTreeMap<String, String>,
    /// Constant names that come from site settings (TS-7), not from TypoScript constants.
    site: BTreeSet<String>,
    /// Per kind: `(path, value)` of plain assignments that name a root path (`...RootPath...`)
    /// or whose value starts with `EXT:`; enough to read Fluid roots and constants.
    // shortcut: other assignments are not kept, add them here if a feature needs their values.
    assigns: [Vec<(String, String)>; 3],
}

impl TsIndex {
    /// Reads all TypoScript and TSconfig files of `project`. Unreadable files are skipped.
    pub fn build(project: &Project) -> Result<Self, Error> {
        let mut index = TsIndex {
            ext: crate::ext::cached_extensions(project)?,
            ..Default::default()
        };
        let mut files = index::find(project, "**/*.typoscript", MAX_FILES);
        files.extend(index::find(project, "**/*.tsconfig", MAX_FILES));
        // TS-1: legacy `setup.txt` / `constants.txt` are TypoScript too.
        files.extend(index::find(project, "**/setup.txt", MAX_FILES));
        files.extend(index::find(project, "**/constants.txt", MAX_FILES));
        for path in files {
            if let Ok(src) = project.read_file(&path) {
                index.add_file(&path, &src);
            }
        }
        for (glob, definitions) in site_settings::GLOBS {
            for path in index::find(project, glob, MAX_FILES) {
                if let Ok(src) = project.read_file(&path) {
                    index.add_site_settings(&path, &src, definitions);
                }
            }
        }
        Ok(index)
    }

    /// Adds the entries of one file.
    fn add_file(&mut self, path: &str, src: &str) {
        let kind = kind_of(path);
        let i = slot(kind);
        for e in entries(src, kind) {
            if kind == SourceKind::Setup
                && let Some(ty) = object_type_of(&e)
            {
                self.types.insert(e.path.clone(), ty.to_string());
            }
            if e.operator == Operator::Assign
                && (e.path.contains("RootPath") || e.value.starts_with("EXT:"))
            {
                self.assigns[i].push((e.path.clone(), e.value.trim().to_string()));
            }
            let at = Range {
                start: text::position(src, e.path_range.start),
                end: text::position(src, e.path_range.end),
            };
            let mut parent = String::new();
            for key in e.path.split('.') {
                self.children[i]
                    .entry(parent.clone())
                    .or_default()
                    .insert(key.to_string());
                if !parent.is_empty() {
                    parent.push('.');
                }
                parent.push_str(key);
            }
            self.defs[i].entry(e.path).or_default().push(Location {
                path: path.to_string(),
                range: at,
            });
        }
    }

    /// Adds the keys of one site settings file as constants (TS-7).
    fn add_site_settings(&mut self, path: &str, src: &str, definitions: bool) {
        let i = slot(SourceKind::Constants);
        for (name, key) in site_settings::scan(src, definitions) {
            let mut parent = String::new();
            for part in name.split('.') {
                self.children[i]
                    .entry(parent.clone())
                    .or_default()
                    .insert(part.to_string());
                if !parent.is_empty() {
                    parent.push('.');
                }
                parent.push_str(part);
            }
            self.defs[i]
                .entry(name.clone())
                .or_default()
                .push(Location {
                    path: path.to_string(),
                    range: Range {
                        start: text::position(src, key.start),
                        end: text::position(src, key.end),
                    },
                });
            self.site.insert(name);
        }
    }

    /// Every known setup key (full dotted path), sorted.
    // shortcut: only tests use it; keep for the property-reference completion (TS-5).
    #[allow(dead_code)]
    pub fn keys(&self) -> Vec<&str> {
        self.defs[0].keys().map(String::as_str).collect()
    }

    /// `(path, value)` of the kept plain assignments of `kind`: root-path settings and `EXT:`
    /// values (see the field `assigns`), in file order.
    pub fn assignments(&self, kind: SourceKind) -> &[(String, String)] {
        &self.assigns[slot(kind)]
    }

    /// Where `path` is set in a file of `kind`.
    fn definitions(&self, kind: SourceKind, path: &str) -> Vec<Location> {
        self.defs[slot(kind)].get(path).cloned().unwrap_or_default()
    }
}

/// The object type an assignment sets (`TEXT` in `lib.x = TEXT`), when the reference knows it.
fn object_type_of(e: &Entry) -> Option<&str> {
    let v = e.value.trim();
    (e.operator == Operator::Assign && ts_ref::is_object_type(v)).then_some(v)
}

/// Object types assigned in the document itself, which the cached index may not have seen yet.
fn local_types(text: &str, kind: SourceKind) -> HashMap<String, String> {
    if kind != SourceKind::Setup {
        return HashMap::new();
    }
    entries(text, kind)
        .iter()
        .filter_map(|e| object_type_of(e).map(|t| (e.path.clone(), t.to_string())))
        .collect()
}

/// The reference table that describes the children of the path `segs`: the nearest object type
/// assigned at or above it (the document first, then the project), else the fixed roots.
fn ref_table(
    index: &TsIndex,
    local: &HashMap<String, String>,
    kind: SourceKind,
    segs: &[&str],
) -> Option<&'static str> {
    for n in (1..=segs.len()).rev() {
        let at = segs[..n].join(".");
        if let Some(ty) = local.get(&at).or_else(|| index.types.get(&at))
            && let Some(table) = ts_ref::resolve(ty, &segs[n..])
        {
            return Some(table);
        }
    }
    ts_ref::static_root(segs, kind)
}

/// Reference properties below the dotted path `parent`.
fn ref_entries(
    index: &TsIndex,
    local: &HashMap<String, String>,
    kind: SourceKind,
    parent: &str,
) -> Vec<RefEntry> {
    let segs: Vec<&str> = parent.split('.').filter(|s| !s.is_empty()).collect();
    if segs.is_empty() {
        return ts_ref::properties_of(&[], kind);
    }
    ref_table(index, local, kind, &segs).map_or_else(Vec::new, ts_ref::entries_of)
}

/// TS-5: the reference description of the last segment of `path` in `doc`, for the hover.
pub fn describe_path(doc: &Document, path: &str) -> Option<&'static str> {
    let kind = doc_kind(doc);
    let index = cached_index(&host::project_of(&doc.path)?)?;
    let local = local_types(&doc.text, kind);
    let segs: Vec<&str> = path.split('.').collect();
    let (last, parent) = segs.split_last()?;
    if parent.is_empty() {
        return (kind == SourceKind::TsConfig)
            .then(|| ts_ref::describe_tsconfig_root(last))
            .flatten();
    }
    ts_ref::describe(last, ref_table(&index, &local, kind, parent)?)
}

/// The index of `project`, rebuilt when the project generation moved since it was built. An
/// editor call never rebuilds: it gets the cached index, possibly stale (see `crate::index`).
pub fn index_for(project: &Project) -> Option<Rc<TsIndex>> {
    index::cached("typoscript", project, |p| TsIndex::build(p).ok())
}

/// Same as [`index_for`]; kept for the callers that only ever read.
pub fn cached_index(project: &Project) -> Option<Rc<TsIndex>> {
    index_for(project)
}

/// Kind of the document being edited.
fn doc_kind(doc: &Document) -> SourceKind {
    if doc.language == "tsconfig" {
        SourceKind::TsConfig
    } else {
        kind_of(&doc.path)
    }
}

/// Where Go to Declaration leads for the TypoScript construct at `at`: a property path goes to
/// every place that sets it, a `{$constant}` to its definition, a copy or reference source to the
/// places that set the source, an `@import` to the resolved file(s). Empty when nothing matches;
/// `EXT:` words in values are left to `ext::definition_at`.
pub fn definition_at(doc: &Document, at: Position) -> Vec<Location> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(project) = host::project_of(&doc.path) else {
        return Vec::new();
    };
    let Some(index) = index_for(&project) else {
        return Vec::new();
    };
    let kind = doc_kind(doc);
    match at_offset(&doc.text, offset, kind) {
        Some(Target::Path { path, .. }) => index.definitions(kind, &path),
        Some(Target::Constant { name, .. }) => index.definitions(SourceKind::Constants, &name),
        Some(Target::ImportTarget { text, .. }) => import_files(&project, &index, &text),
        Some(Target::ExtPath { .. }) => Vec::new(),
        None => {
            if let Some(class) = php_class_at(&doc.text, kind, offset) {
                return services::class_files_for(&doc.path, &class)
                    .into_iter()
                    .map(|path| Location {
                        path,
                        range: Range::default(),
                    })
                    .collect();
            }
            let sourced = |e: &Entry| e.source.is_some() && e.value_range.contains(&offset);
            match entries(&doc.text, kind).into_iter().find(sourced) {
                Some(Entry {
                    source: Some(s), ..
                }) => index.definitions(kind, &s),
                _ => Vec::new(),
            }
        }
    }
}

/// TS-9: the PHP class named by the value at `offset` of a `userFunc` (`Vendor\\Class->method`) or
/// `dataProcessing` (`Vendor\\DataProcessing\\XProcessor`) assignment.
fn php_class_at(src: &str, kind: SourceKind, offset: usize) -> Option<String> {
    let e = entries(src, kind)
        .into_iter()
        .find(|e| e.operator == Operator::Assign && e.value_range.contains(&offset))?;
    let wanted = e.path.rsplit('.').next() == Some("userFunc")
        || e.path.split('.').any(|s| s == "dataProcessing");
    let value = e.value.trim();
    let class = value.split("->").next()?.trim().trim_start_matches('\\');
    (wanted && class.contains('\\') && !class.contains(char::is_whitespace))
        .then(|| class.to_string())
}

/// Files an `@import` target points at: one file, or every match of a `*` pattern.
fn import_files(project: &Project, index: &TsIndex, target: &str) -> Vec<Location> {
    let target = target.strip_prefix("FILE:").unwrap_or(target);
    let Some(path) = index.ext.resolve(target) else {
        return Vec::new();
    };
    let files = if path.contains('*') {
        let root = project.root().unwrap_or_default();
        let rel = path
            .strip_prefix(root.trim_end_matches('/'))
            .unwrap_or(&path);
        index::find(project, rel.trim_start_matches('/'), MAX_ITEMS as u32)
    } else if index::contains(project, &path) {
        vec![path]
    } else {
        Vec::new()
    };
    files
        .into_iter()
        .map(|path| Location {
            path,
            range: Range::default(),
        })
        .collect()
}

/// Completion items for `{$`, child keys after a dotted prefix, and `EXT:` keys and paths.
/// At most 200 items; uses the cached index and rebuilds it only when none exists yet.
pub fn completion(doc: &Document, at: Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(project) = host::project_of(&doc.path) else {
        return Vec::new();
    };
    let Some(index) = cached_index(&project) else {
        return Vec::new();
    };
    let line_start = doc.text[..offset].rfind('\n').map_or(0, |i| i + 1);
    let before = &doc.text[line_start..offset];
    // Replace range from byte `from` of the line to the caret.
    let replace = |from: usize| Range {
        start: text::position(&doc.text, line_start + from),
        end: text::position(&doc.text, offset),
    };
    let mut items = if let Some(ctx) = completion_context(before) {
        ext_items(&project, &index, ctx, &replace)
    } else if let Some(i) = before.rfind("{$").filter(|&i| !before[i..].contains('}')) {
        constant_items(&index, &before[i + 2..], &replace(i + 2))
    } else {
        key_items(doc, &index, line_start, before, &replace)
    };
    items.truncate(MAX_ITEMS);
    items
}

/// Constants whose name starts with `typed`.
fn constant_items(index: &TsIndex, typed: &str, replace: &Range) -> Vec<CompletionItem> {
    index.defs[slot(SourceKind::Constants)]
        .iter()
        .filter(|(name, _)| name.starts_with(typed))
        .take(MAX_ITEMS)
        .map(|(name, at)| {
            let mut item = CompletionItem::new(name, CompletionKind::Constant);
            item.detail = if index.site.contains(name) && at.len() == 1 {
                Some("site setting".to_string())
            } else {
                at.first().map(|l| l.path.clone())
            };
            item.replace = Some(*replace);
            item
        })
        .collect()
}

/// Child keys of the path being typed, relative to the block the caret is in.
fn key_items(
    doc: &Document,
    index: &TsIndex,
    line_start: usize,
    before: &str,
    replace: &dyn Fn(usize) -> Range,
) -> Vec<CompletionItem> {
    let typed = before.trim_start();
    if !typed
        .chars()
        .all(|c| c.is_alphanumeric() || "_.-".contains(c))
    {
        return Vec::new();
    }
    let kind = doc_kind(doc);
    let (rel, partial) = typed.rsplit_once('.').unwrap_or(("", typed));
    let block = parse(&doc.text, kind)
        .symbols
        .into_iter()
        .filter(|s| s.range.start < line_start && line_start <= s.range.end)
        .max_by_key(|s| s.depth)
        .map(|s| s.path);
    let parent = [block.as_deref().unwrap_or(""), rel]
        .iter()
        .filter(|p| !p.is_empty())
        .copied()
        .collect::<Vec<_>>()
        .join(".");
    let from = before.len() - partial.len();
    let mut items: Vec<CompletionItem> = index.children[slot(kind)]
        .get(&parent)
        .into_iter()
        .flatten()
        .filter(|k| k.starts_with(partial))
        .take(MAX_ITEMS)
        .map(|k| {
            let mut item = CompletionItem::new(k, CompletionKind::Property);
            item.detail = Some(if parent.is_empty() {
                k.clone()
            } else {
                format!("{parent}.{k}")
            });
            item.replace = Some(replace(from));
            item
        })
        .collect();
    let local = local_types(&doc.text, kind);
    for r in ref_entries(index, &local, kind, &parent) {
        if items.len() >= MAX_ITEMS {
            break;
        }
        if r.name.starts_with(partial) && !items.iter().any(|i| i.label == r.name) {
            let mut item = CompletionItem::new(r.name, CompletionKind::Property);
            item.detail = Some("reference".into());
            item.documentation = Some(if r.hints.is_empty() {
                r.description.to_string()
            } else {
                format!("{}\n\nValues: {}", r.description, r.hints.join(", "))
            });
            item.replace = Some(replace(from));
            items.push(item);
        }
    }
    items
}

/// Extension keys, or the folders and files of one extension directory.
fn ext_items(
    project: &Project,
    index: &TsIndex,
    ctx: ExtCompletion,
    replace: &dyn Fn(usize) -> Range,
) -> Vec<CompletionItem> {
    match ctx {
        ExtCompletion::ExtensionKey { prefix, start } => index
            .ext
            .keys()
            .into_iter()
            .filter(|k| k.starts_with(&prefix))
            .map(|k| {
                let mut item = CompletionItem::new(k, CompletionKind::Module);
                item.replace = Some(replace(start));
                item
            })
            .collect(),
        ExtCompletion::Path {
            ext_key,
            prefix,
            start,
        } => {
            let Some(root) = index.ext.root_of(&ext_key) else {
                return Vec::new();
            };
            let (dir, name) = prefix
                .rsplit_once('/')
                .map_or(("", prefix.as_str()), |(d, n)| (d, n));
            let base = if dir.is_empty() {
                root.to_string()
            } else {
                format!("{root}/{dir}")
            };
            let project_root = project.root().unwrap_or_default();
            let rel = base
                .strip_prefix(project_root.trim_end_matches('/'))
                .unwrap_or(&base);
            // shortcut: filters the subtree (1000 files) of the cached listing to find the next
            // level; upgrade when `Project` gains a directory listing.
            let files = index::find(
                project,
                &format!("{}/**", rel.trim_start_matches('/')),
                1000,
            );
            let mut names = BTreeMap::new();
            for file in &files {
                let Some(rest) = file.strip_prefix(&format!("{base}/")) else {
                    continue;
                };
                match rest.split_once('/') {
                    Some((folder, _)) => names.insert(format!("{folder}/"), CompletionKind::Folder),
                    None => names.insert(rest.to_string(), CompletionKind::File),
                };
            }
            let from = start + prefix.len() - name.len();
            names
                .into_iter()
                .filter(|(n, _)| n.starts_with(name))
                .map(|(n, kind)| {
                    let mut item = CompletionItem::new(&n, kind);
                    item.replace = Some(replace(from));
                    item
                })
                .collect()
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    const COMPOSER: &str = r#"{"name":"v/my-ext","type":"typo3-cms-extension","extra":{"typo3/cms":{"extension-key":"my_ext"}}}"#;

    fn project() -> (MockHost, Project) {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/my_ext/composer.json", COMPOSER);
        let project = host::project_of("/p/a.typoscript").expect("project");
        (mock, project)
    }

    fn doc(path: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: if path.ends_with(".tsconfig") {
                "tsconfig"
            } else {
                "typoscript"
            }
            .into(),
            version: 1,
            text: text.into(),
        }
    }

    fn pos(line: u32, character: u32) -> Position {
        Position { line, character }
    }

    fn labels(items: &[CompletionItem]) -> Vec<&str> {
        items.iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn ts_kind_of_classifies_files_by_name_and_folder() {
        assert_eq!(kind_of("/p/constants.typoscript"), SourceKind::Constants);
        assert_eq!(
            kind_of("/p/e/Configuration/TypoScript/constants_extra.typoscript"),
            SourceKind::Constants
        );
        assert_eq!(
            kind_of("/p/e/other/constants_extra.typoscript"),
            SourceKind::Setup
        );
        assert_eq!(
            kind_of("/p/e/Configuration/page.tsconfig"),
            SourceKind::TsConfig
        );
        assert_eq!(kind_of("/p/e/setup.typoscript"), SourceKind::Setup);
    }

    #[test]
    fn ts6_index_collects_paths_from_typoscript_and_tsconfig_files() {
        let (mock, project) = project();
        mock.add_file(
            "/p/a.typoscript",
            "lib.menu = TEXT\nlib {\n  footer = TEXT\n}\n",
        );
        mock.add_file("/p/b.typoscript", "lib.menu.value = x\n");
        mock.add_file("/p/c.tsconfig", "mod.web_layout.x = 1\n");
        mock.add_file("/p/constants.typoscript", "plugin.a.b = 1\n");
        let index = TsIndex::build(&project).unwrap();
        assert_eq!(index.keys(), ["lib.footer", "lib.menu", "lib.menu.value"]);
        assert_eq!(index.definitions(SourceKind::Setup, "lib.menu").len(), 1);
        assert_eq!(
            index.definitions(SourceKind::Setup, "lib.menu.value")[0].path,
            "/p/b.typoscript"
        );
        assert_eq!(
            index.definitions(SourceKind::Constants, "plugin.a.b").len(),
            1
        );
        assert_eq!(
            index
                .definitions(SourceKind::TsConfig, "mod.web_layout.x")
                .len(),
            1
        );
        let loc = &index.definitions(SourceKind::Setup, "lib.footer")[0];
        assert_eq!(loc.range.start, pos(2, 2));
        assert_eq!(loc.range.end, pos(2, 8));
    }

    #[test]
    fn ts6_index_is_cached_and_rebuilt_only_when_the_generation_changes() {
        let (mock, project) = project();
        mock.add_file("/p/a.typoscript", "lib.a = 1\n");
        let first = index_for(&project).unwrap();
        mock.add_file("/p/b.typoscript", "lib.b = 1\n");
        let same = index_for(&project).unwrap();
        assert!(Rc::ptr_eq(&first, &same));
        assert_eq!(same.keys(), ["lib.a"]);
        mock.bump_project_generation("/p");
        // The mock snapshots the generation when a project handle is made.
        let project = host::project_of("/p/a.typoscript").unwrap();
        let fresh = index_for(&project).unwrap();
        assert!(!Rc::ptr_eq(&first, &fresh));
        assert_eq!(fresh.keys(), ["lib.a", "lib.b"]);
    }

    #[test]
    fn ts9_definition_of_a_path_segment_lists_every_place_that_sets_it() {
        let (mock, _project) = project();
        mock.add_file("/p/a.typoscript", "lib.menu = TEXT\n");
        mock.add_file("/p/b.typoscript", "lib.menu = HMENU\nlib.menu.x = 1\n");
        let d = doc("/p/c.typoscript", "lib.menu.x = 2\n");
        let got = definition_at(&d, pos(0, 5));
        let files: Vec<_> = got.iter().map(|l| l.path.as_str()).collect();
        assert_eq!(files, ["/p/a.typoscript", "/p/b.typoscript"]);
        let got = definition_at(&d, pos(0, 9));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, "/p/b.typoscript");
        assert_eq!(got[0].range.start.line, 1);
        assert!(definition_at(&d, pos(0, 13)).is_empty());
    }

    #[test]
    fn ts9_definition_of_a_copy_or_reference_source_goes_to_the_source() {
        let (mock, _project) = project();
        mock.add_file("/p/a.typoscript", "lib.menu = TEXT\n");
        let d = doc(
            "/p/c.typoscript",
            "lib {\n  top < lib.menu\n  low =< lib.menu\n}\n",
        );
        for line in [1, 2] {
            let got = definition_at(&d, pos(line, 13));
            assert_eq!(got.len(), 1, "line {line}: {got:?}");
            assert_eq!(got[0].path, "/p/a.typoscript");
        }
    }

    #[test]
    fn ts9_definition_of_a_constant_goes_to_the_constants_file() {
        let (mock, _project) = project();
        mock.add_file(
            "/p/e/Configuration/TypoScript/constants.typoscript",
            "plugin.a.b = 1\n",
        );
        mock.add_file(
            "/p/e/Configuration/TypoScript/setup.typoscript",
            "plugin.a.b = 2\n",
        );
        let d = doc("/p/c.typoscript", "x = {$plugin.a.b}\n");
        let got = definition_at(&d, pos(0, 8));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            got[0].path,
            "/p/e/Configuration/TypoScript/constants.typoscript"
        );
    }

    #[test]
    fn ts1_txt_files_are_typoscript_sources() {
        assert_eq!(kind_of("/p/x/constants.txt"), SourceKind::Constants);
        assert_eq!(kind_of("/p/x/setup.txt"), SourceKind::Setup);
        let (mock, _project) = project();
        mock.add_file("/p/old/constants.txt", "plugin.legacy.a = 1\n");
        mock.add_file("/p/old/setup.txt", "lib.legacy = TEXT\n");
        let d = doc("/p/s.typoscript", "x = {$plugin.leg");
        assert_eq!(
            labels(&completion(&d, pos(0, 15), None)),
            ["plugin.legacy.a"]
        );
        let d = doc("/p/s.typoscript", "x = {$plugin.legacy.a}\n");
        assert_eq!(definition_at(&d, pos(0, 10)).len(), 1);
        assert_eq!(index_for(&project().1).unwrap().keys(), ["lib.legacy"]);
    }

    #[test]
    fn ts7_site_settings_complete_and_resolve_after_the_constant_opener() {
        let (mock, _project) = project();
        mock.add_file("/p/config/sites/main/settings.yaml", "my:\n  color: red\n");
        mock.add_file(
            "/p/packages/my_ext/Configuration/Sets/Base/settings.definitions.yaml",
            "settings:\n  my.size:\n    type: int\n",
        );
        mock.add_file("/p/constants.typoscript", "my.plain = 1\n");
        let d = doc("/p/s.typoscript", "x = {$my.");
        let got = completion(&d, pos(0, 9), Some("$"));
        assert_eq!(labels(&got), ["my.color", "my.plain", "my.size"]);
        assert_eq!(got[0].detail.as_deref(), Some("site setting"));
        assert_eq!(got[1].detail.as_deref(), Some("/p/constants.typoscript"));
        let d = doc("/p/s.typoscript", "x = {$my.color}\n");
        let found = definition_at(&d, pos(0, 9));
        assert_eq!(found.len(), 1, "{found:?}");
        assert_eq!(found[0].path, "/p/config/sites/main/settings.yaml");
        assert_eq!(found[0].range.start, pos(1, 2));
    }

    #[test]
    fn ts9_user_func_and_data_processing_classes_go_to_their_php_files() {
        let (mock, _project) = project();
        mock.add_file(
            "/p/packages/my_ext/composer.json",
            r#"{"name":"v/my-ext","type":"typo3-cms-extension","autoload":{"psr-4":{"Vendor\\MyExt\\":"Classes/"}},"extra":{"typo3/cms":{"extension-key":"my_ext"}}}"#,
        );
        let class = "/p/packages/my_ext/Classes/DataProcessing/XProcessor.php";
        mock.add_file(class, "<?php\n");
        let hub = "/p/packages/my_ext/Classes/Hub.php";
        mock.add_file(hub, "<?php\n");
        let src = "page.10.userFunc = Vendor\\MyExt\\Hub->run\ndataProcessing.10 = Vendor\\MyExt\\DataProcessing\\XProcessor\ndataProcessing.10.as = Vendor\\MyExt\\Nope\nlib.x = Vendor\\MyExt\\Hub\n";
        let d = doc("/p/s.typoscript", src);
        let at_line = |l: u32| {
            definition_at(&d, pos(l, 22))
                .into_iter()
                .map(|x| x.path)
                .collect::<Vec<_>>()
        };
        assert_eq!(at_line(0), [hub]);
        assert_eq!(at_line(1), [class]);
        assert!(at_line(2).is_empty(), "class file missing");
        assert!(at_line(3).is_empty(), "only userFunc and dataProcessing");
    }

    #[test]
    fn ts7_definition_of_an_import_resolves_a_file_and_expands_wildcards() {
        let (mock, _project) = project();
        mock.add_file(
            "/p/packages/my_ext/Configuration/TypoScript/one.typoscript",
            "a = 1\n",
        );
        mock.add_file(
            "/p/packages/my_ext/Configuration/TypoScript/two.typoscript",
            "a = 1\n",
        );
        mock.add_file(
            "/p/packages/my_ext/Configuration/TypoScript/x.txt",
            "a = 1\n",
        );
        let one = doc(
            "/p/c.typoscript",
            "@import 'EXT:my_ext/Configuration/TypoScript/one.typoscript'\n",
        );
        let got = definition_at(&one, pos(0, 20));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(
            got[0].path,
            "/p/packages/my_ext/Configuration/TypoScript/one.typoscript"
        );
        let many = doc(
            "/p/c.typoscript",
            "@import 'EXT:my_ext/Configuration/TypoScript/*.typoscript'\n",
        );
        let got = definition_at(&many, pos(0, 20));
        let files: Vec<_> = got
            .iter()
            .map(|l| l.path.rsplit('/').next().unwrap())
            .collect();
        assert_eq!(files, ["one.typoscript", "two.typoscript"]);
        let missing = doc("/p/c.typoscript", "@import 'EXT:my_ext/nope.typoscript'\n");
        assert!(definition_at(&missing, pos(0, 20)).is_empty());
    }

    #[test]
    fn ts6_completion_after_constant_opener_lists_constants() {
        let (mock, _project) = project();
        mock.add_file(
            "/p/constants.typoscript",
            "plugin.a.b = 1\nplugin.a.c = 2\nother.x = 3\n",
        );
        let d = doc("/p/s.typoscript", "x = {$plugin.a.");
        let got = completion(&d, pos(0, 15), Some("$"));
        assert_eq!(labels(&got), ["plugin.a.b", "plugin.a.c"]);
        assert_eq!(got[0].kind, Some(CompletionKind::Constant));
        let r = got[0].replace.unwrap();
        assert_eq!((r.start, r.end), (pos(0, 6), pos(0, 15)));
        let closed = doc("/p/s.typoscript", "x = {$plugin.a.b} y");
        assert!(completion(&closed, pos(0, 19), None).is_empty());
    }

    #[test]
    fn ts6_completion_lists_child_keys_set_anywhere_in_the_project() {
        let (mock, _project) = project();
        mock.add_file(
            "/p/a.typoscript",
            "lib.menu.main = 1\nlib.menu.sub = 1\nlib.foot = 1\n",
        );
        mock.add_file("/p/b.typoscript", "lib.menu.main.x = 1\n");
        let top = doc("/p/s.typoscript", "li");
        assert_eq!(labels(&completion(&top, pos(0, 2), None)), ["lib"]);
        let dotted = doc("/p/s.typoscript", "lib.menu.");
        let got = completion(&dotted, pos(0, 9), Some("."));
        assert_eq!(labels(&got), ["main", "sub"]);
        let r = got[0].replace.unwrap();
        assert_eq!((r.start, r.end), (pos(0, 9), pos(0, 9)));
        let partial = doc("/p/s.typoscript", "lib.menu.ma");
        assert_eq!(labels(&completion(&partial, pos(0, 11), None)), ["main"]);
    }

    #[test]
    fn ts6_completion_inside_a_block_is_relative_to_the_block() {
        let (mock, _project) = project();
        mock.add_file("/p/a.typoscript", "lib.menu.main = 1\nlib.menu.sub = 1\n");
        let d = doc("/p/s.typoscript", "lib.menu {\n  \n}\n");
        assert_eq!(labels(&completion(&d, pos(1, 2), None)), ["main", "sub"]);
        let after = doc("/p/s.typoscript", "lib.menu {\n}\n\n");
        assert_eq!(labels(&completion(&after, pos(2, 0), None)), ["lib"]);
        let value = doc("/p/s.typoscript", "lib.menu = ");
        assert!(completion(&value, pos(0, 11), None).is_empty());
    }

    #[test]
    fn ts8_completion_after_ext_lists_extension_keys() {
        let (_mock, _project) = project();
        let d = doc("/p/s.typoscript", "@import 'EXT:my");
        let got = completion(&d, pos(0, 15), None);
        assert_eq!(labels(&got), ["my_ext"]);
        let r = got[0].replace.unwrap();
        assert_eq!((r.start, r.end), (pos(0, 13), pos(0, 15)));
        assert!(completion(&doc("/p/s.typoscript", "EXT:zz"), pos(0, 6), None).is_empty());
    }

    #[test]
    fn ts8_completion_after_ext_key_lists_folders_and_files() {
        let (mock, _project) = project();
        let base = "/p/packages/my_ext/Configuration";
        mock.add_file(&format!("{base}/TypoScript/setup.typoscript"), "");
        mock.add_file(&format!("{base}/TypoScript/constants.typoscript"), "");
        mock.add_file(&format!("{base}/page.tsconfig"), "");
        let d = doc("/p/s.typoscript", "@import 'EXT:my_ext/Configuration/");
        let got = completion(&d, pos(0, 34), None);
        assert_eq!(labels(&got), ["TypoScript/", "page.tsconfig"]);
        assert_eq!(got[0].kind, Some(CompletionKind::Folder));
        assert_eq!(got[1].kind, Some(CompletionKind::File));
        let deeper = doc(
            "/p/s.typoscript",
            "@import 'EXT:my_ext/Configuration/TypoScript/s",
        );
        let got = completion(&deeper, pos(0, 46), None);
        assert_eq!(labels(&got), ["setup.typoscript"]);
        let r = got[0].replace.unwrap();
        assert_eq!((r.start, r.end), (pos(0, 45), pos(0, 46)));
        let top = doc("/p/s.typoscript", "x = EXT:my_ext/");
        assert_eq!(
            labels(&completion(&top, pos(0, 15), None)),
            ["Configuration/", "composer.json"]
        );
    }

    #[test]
    fn ts6_completion_is_capped_and_never_rebuilds_a_cached_index() {
        let (mock, _project) = project();
        let many: String = (0..300).map(|i| format!("lib.k{i:03} = 1\n")).collect();
        mock.add_file("/p/a.typoscript", &many);
        let d = doc("/p/s.typoscript", "lib.");
        assert_eq!(completion(&d, pos(0, 4), None).len(), 200);
        mock.add_file("/p/b.typoscript", "lib.zzz = 1\n");
        mock.bump_project_generation("/p");
        let got = completion(&d, pos(0, 4), None);
        assert!(!labels(&got).contains(&"zzz"), "stale index must be reused");
        let project = host::project_of("/p/a.typoscript").unwrap();
        assert!(index_for(&project).unwrap().keys().contains(&"lib.zzz"));
    }

    #[test]
    fn ts6_completion_works_inside_a_block_still_being_typed() {
        let (mock, _project) = project();
        mock.add_file("/p/a.typoscript", "lib.menu.main = 1\n");
        let d = doc("/p/s.typoscript", "lib.menu {\n  ma");
        assert_eq!(labels(&completion(&d, pos(1, 4), None)), ["main"]);
    }

    fn reference(items: &[CompletionItem]) -> Vec<&str> {
        items
            .iter()
            .filter(|i| i.detail.as_deref() == Some("reference"))
            .map(|i| i.label.as_str())
            .collect()
    }

    #[test]
    fn ts5_completion_offers_reference_properties_of_an_object_type() {
        let (mock, _project) = project();
        mock.add_file("/p/a.typoscript", "lib.x = TEXT\nlib.x.extra = 1\n");
        let d = doc("/p/s.typoscript", "lib.x.");
        let got = completion(&d, pos(0, 6), Some("."));
        let refs = reference(&got);
        assert!(
            refs.contains(&"value") && refs.contains(&"noTrimWrap"),
            "{refs:?}"
        );
        assert!(labels(&got).contains(&"extra"), "project keys stay");
        let item = got.iter().find(|i| i.label == "value").unwrap();
        assert_eq!(item.kind, Some(CompletionKind::Property));
        assert!(item.documentation.as_deref().is_some_and(|d| !d.is_empty()));
        let partial = doc("/p/s.typoscript", "lib.x.wr");
        assert_eq!(
            labels(&completion(&partial, pos(0, 8), None)),
            ["wrap", "wrap2"]
        );
    }

    #[test]
    fn ts5_completion_reference_works_in_blocks_and_for_types_set_in_the_open_document() {
        let (_mock, _project) = project();
        let d = doc("/p/s.typoscript", "lib.y = COA\nlib.y {\n  \n}\n");
        let got = completion(&d, pos(2, 2), None);
        assert!(reference(&got).contains(&"stdWrap"), "{:?}", labels(&got));
        let nested = doc("/p/s.typoscript", "lib.y = TEXT\nlib.y.stdWrap.typolink.");
        let got = completion(&nested, pos(1, 23), None);
        assert!(reference(&got).contains(&"parameter"), "{:?}", labels(&got));
    }

    #[test]
    fn ts5_completion_reference_for_page_config_and_tsconfig_roots() {
        let (mock, _project) = project();
        mock.add_file("/p/a.typoscript", "page = PAGE\n");
        let d = doc("/p/s.typoscript", "page.config.send");
        assert_eq!(
            reference(&completion(&d, pos(0, 16), None)),
            ["sendCacheHeaders"]
        );
        let bare = doc("/p/s.typoscript", "config.doc");
        assert_eq!(reference(&completion(&bare, pos(0, 10), None)), ["doctype"]);
        let ts = doc("/p/c.tsconfig", "TCE");
        assert_eq!(
            reference(&completion(&ts, pos(0, 3), None)),
            ["TCEFORM", "TCEMAIN"]
        );
        let field = doc("/p/c.tsconfig", "TCEFORM.pages.title.dis");
        assert_eq!(
            reference(&completion(&field, pos(0, 23), None)),
            ["disabled"]
        );
        let dp = doc(
            "/p/s.typoscript",
            "lib.z = FLUIDTEMPLATE\nlib.z.dataProcessing.10 = menu\nlib.z.dataProcessing.10.lev",
        );
        assert_eq!(reference(&completion(&dp, pos(2, 26), None)), ["levels"]);
    }

    #[test]
    fn ts5_completion_offers_nothing_of_the_reference_for_unknown_paths_and_stays_capped() {
        let (mock, _project) = project();
        mock.add_file("/p/a.typoscript", "lib.q = 1\n");
        let many: String = (0..300).map(|i| format!("lib.t.k{i:03} = 1\n")).collect();
        mock.add_file("/p/b.typoscript", &format!("lib.t = TEXT\n{many}"));
        let d = doc("/p/s.typoscript", "lib.t.");
        assert_eq!(completion(&d, pos(0, 6), None).len(), 200);
        let q = doc("/p/s.typoscript", "lib.q.");
        assert!(reference(&completion(&q, pos(0, 6), None)).is_empty());
    }

    /// Reads a real tree (env `T3_PROJECT_ROOT`, read-only) into the mock and prints counts and
    /// timings only. Run with `-- --ignored --nocapture`.
    #[test]
    #[ignore]
    fn real_tree_index_and_lookup_timings() {
        use std::time::Instant;
        let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
            return;
        };
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name();
                if p.is_dir() {
                    if name != ".git" && name != "node_modules" {
                        walk(&p, out);
                    }
                } else if p
                    .extension()
                    .is_some_and(|x| x == "typoscript" || x == "tsconfig")
                    || name == "composer.json"
                {
                    out.push(p);
                }
            }
        }
        let mut paths = Vec::new();
        walk(std::path::Path::new(&root), &mut paths);
        let mock = MockHost::install();
        mock.set_project_root(Some(&root));
        let mut ts_files = 0;
        for p in &paths {
            let Ok(src) = std::fs::read_to_string(p) else {
                continue;
            };
            let name = p.to_string_lossy();
            ts_files += usize::from(!name.ends_with("composer.json"));
            mock.add_file(&name, &src);
        }
        let project = host::project_of(&format!("{root}/x.typoscript")).expect("project");
        let t = Instant::now();
        let index = index_for(&project).expect("index");
        let build = t.elapsed();
        let paths_n = index.keys().len();
        let t = Instant::now();
        let again = index_for(&project).expect("index");
        let cached = t.elapsed();
        assert!(Rc::ptr_eq(&index, &again));
        let key = index
            .keys()
            .get(paths_n / 2)
            .copied()
            .unwrap_or("lib")
            .to_string();
        let t = Instant::now();
        let hits = index.definitions(SourceKind::Setup, &key).len();
        let lookup = t.elapsed();
        let d = doc(&format!("{root}/s.typoscript"), "lib.");
        let t = Instant::now();
        let items = completion(&d, pos(0, 4), None).len();
        let complete = t.elapsed();
        println!(
            "files={ts_files} setup_paths={paths_n} extensions={} build={build:?} \
             cached_index_for={cached:?} definition_lookup(hits={hits})={lookup:?} \
             completion(items={items})={complete:?}",
            index.ext.keys().len()
        );
    }
}
