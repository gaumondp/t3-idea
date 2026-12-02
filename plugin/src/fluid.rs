//! Fluid glue: ViewHelper, partial, layout and section navigation, completion and diagnostics.
//!
//! Namespaces come from the template itself plus every `ext_localconf.php` of the project
//! (`$GLOBALS['TYPO3_CONF_VARS']['SYS']['fluid']['namespaces'][prefix]`). A ViewHelper name
//! resolves to its PHP class file through the PSR-4 maps of the project's `composer.json`
//! files. Partials and layouts resolve under `Resources/Private/{Partials,Layouts}` of the
//! template's own extension first, then every other extension.
//!
//! Roots set in TypoScript (`partialRootPaths.N`, `layoutRootPaths.N`, also through
//! `{$constants}`, resolved with the `EXT:` map) are searched after the extension's own roots.
//! Once any such root resolves, a partial or layout is reported missing unless it exists in an
//! own-extension root or a TypoScript root.
//!
//! Fluid components (a namespace whose PHP namespace has no `ViewHelpers` segment, or that names
//! a `ComponentCollection` class) map `<ns:molecule.teaser>` to `Molecule/Teaser/Teaser.html` or
//! `Molecule/Teaser.html` under the namespace directory (for a class: the class file's folder).
//!
//! `shortcut:` the index (composer files, `ext_localconf.php`, ViewHelper, partial and layout
//! file lists) is rebuilt once per `Project::generation`. `templateRootPaths` are not read
//! (nothing here searches templates). Relative (non `EXT:`) roots are ignored.

use std::collections::{HashMap, HashSet};
use std::ops::Range as Bytes;
use std::rc::Rc;

use openidea_plugin::diagnostics::Document;
use openidea_plugin::host::{self, Project};
use openidea_plugin::providers::{CompletionItem, CompletionKind};
use openidea_plugin::{Diagnostic, Error, Location, Position, Range, Severity, text};
use t3idea_fluid::{
    Namespaces, RefKind, ViewHelperUsage, find_references, find_sections, find_viewhelpers,
    variables_at,
};
use t3idea_project::composer::parse_composer;
use t3idea_typoscript::SourceKind;

use crate::ts_nav;

/// Longest completion list returned.
const MAX_ITEMS: usize = 200;

/// Common core `f:` ViewHelpers offered after `<f:`.
const CORE: &[&str] = &[
    "if",
    "then",
    "else",
    "for",
    "variable",
    "render",
    "translate",
    "section",
    "layout",
    "comment",
    "format.html",
    "format.raw",
    "format.date",
    "format.nl2br",
    "link.page",
    "link.action",
    "uri.page",
    "uri.resource",
    "image",
    "media",
    "alias",
    "switch",
    "case",
    "defaultCase",
    "cObject",
    "security.ifAuthenticated",
    "security.ifHasRole",
    "count",
    "flashMessages",
    "form",
    "link.typolink",
    "uri.typolink",
    "spaceless",
    "debug",
    "or",
    "groupedFor",
    "asset.css",
    "asset.script",
];

/// One folder with a `composer.json` and its PSR-4 maps.
struct Ext {
    root: String,
    /// True for `type: typo3-cms-extension` (the only ones searched for partials and layouts).
    is_ext: bool,
    /// `(namespace prefix ending in a backslash, absolute directory)`.
    psr4: Vec<(String, String)>,
}

/// Everything the Fluid features need to know about a project, built once per generation.
pub(crate) struct Index {
    exts: Vec<Ext>,
    /// `(prefix, php namespace)` from every `ext_localconf.php`.
    extra: Vec<(String, String)>,
    /// Absolute paths of `**/ViewHelpers/**/*ViewHelper.php`.
    vh_files: Vec<String>,
    /// Absolute paths of every `Resources/Private/Partials/**/*.html`.
    partials: Vec<String>,
    /// Absolute paths of every `Resources/Private/Layouts/**/*.html`.
    layouts: Vec<String>,
    /// Every trailing path part of every `Resources/Private/**/*.html` (`a/b/C.html`, `b/C.html`, `C.html`).
    html_suffixes: HashSet<String>,
    /// Every `Resources/Private/**/*.html`, to list files under TypoScript roots.
    private_html: Vec<String>,
    /// Absolute folders from `partialRootPaths` and `layoutRootPaths` that resolved.
    ts_partials: Vec<String>,
    ts_layouts: Vec<String>,
    /// See [`TsRoots::open`].
    ts_open: Vec<(String, RootKind)>,
    /// Every folder set as a template, partial or layout root in TypoScript.
    ts_all: Vec<String>,
    /// Roots of the extensions with a `Configuration/Backend/Modules.php`.
    backend_exts: Vec<String>,
}

/// Layouts of `typo3/cms-backend` (13 and 14) a backend module view finds after its own roots.
const CORE_BACKEND_LAYOUTS: [&str; 5] = [
    "Module",
    "ElementBrowser",
    "ElementBrowserWithNavigation",
    "LinkBrowser",
    "Login",
];
/// Partials of `typo3/cms-backend` (13 and 14) meant for module templates.
const CORE_BACKEND_PARTIALS: [&str; 6] = [
    "DocHeader",
    "ButtonBar",
    "Menus/SelectBoxJumpMenu",
    "ModuleTemplate/StateIcon",
    "ModuleTemplate/Tabs",
    "MultiRecordSelection/Actions",
];

/// Kind of a TypoScript root path setting.
#[derive(Clone, Copy, PartialEq)]
enum RootKind {
    Template,
    Partial,
    Layout,
}

/// A `*RootPath(s)` setting `path` split as `(kind, object, base)`: `object` is the path before
/// the setting key and `base` is true for the singular form or the index `0`, the roots a
/// TYPO3 extension sets for its own object.
fn root_setting(path: &str) -> Option<(RootKind, &str, bool)> {
    let (key_path, index) = match path.rsplit_once('.') {
        Some((head, last)) if !last.is_empty() && last.bytes().all(|c| c.is_ascii_digit()) => {
            (head, Some(last))
        }
        _ => (path, None),
    };
    let (object, key) = key_path.rsplit_once('.').unwrap_or(("", key_path));
    let kind = match key.trim_end_matches('s') {
        "templateRootPath" => RootKind::Template,
        "partialRootPath" => RootKind::Partial,
        "layoutRootPath" => RootKind::Layout,
        _ => return None,
    };
    let base = index.is_none_or(|i| i.bytes().all(|c| c == b'0'));
    Some((kind, object, base))
}

/// Root folders set in TypoScript.
#[derive(Default)]
struct TsRoots {
    partials: Vec<String>,
    layouts: Vec<String>,
    /// Folders of objects that also take partials or layouts from roots outside the project:
    /// an object with no base root of that kind (`lib.contentElement.partialRootPaths.200` over
    /// the `.0` of fluid_styled_content), or with an `EXT:` root of an extension not in the
    /// project. As `(folder, kind)`, the kind being the one whose roots are unknown.
    open: Vec<(String, RootKind)>,
    /// Every folder that resolved, templates included.
    all: Vec<String>,
}

/// Root folders set in TypoScript (see [`TsRoots`]).
fn typoscript_roots(project: &Project) -> TsRoots {
    let (Some(ts), Ok(map)) = (
        ts_nav::index_for(project),
        crate::ext::cached_extensions(project),
    ) else {
        return Default::default();
    };
    let constant = |name: &str| {
        ts.assignments(SourceKind::Constants)
            .iter()
            .rev()
            .find(|(p, _)| p == name)
            .map(|(_, v)| v.clone())
    };
    let mut out = TsRoots::default();
    // Per object: its resolved folders, the kinds with a base root, whether a root is foreign.
    let mut objects: HashMap<&str, (Vec<String>, Vec<RootKind>, bool)> = HashMap::new();
    for (path, value) in ts.assignments(SourceKind::Setup) {
        let Some((kind, object, base)) = root_setting(path) else {
            continue;
        };
        let mut value = value.clone();
        for _ in 0..3 {
            let Some(name) = value.strip_prefix("{$").and_then(|v| v.strip_suffix('}')) else {
                break;
            };
            let Some(v) = constant(name) else { break };
            value = v;
        }
        let entry = objects.entry(object).or_default();
        if base {
            entry.1.push(kind);
        }
        let Some(dir) = map.resolve(&value) else {
            entry.2 |= value.starts_with("EXT:");
            continue;
        };
        let dir = dir.trim_end_matches('/').to_string();
        let list = match kind {
            RootKind::Partial => &mut out.partials,
            RootKind::Layout => &mut out.layouts,
            RootKind::Template => &mut out.all,
        };
        if !list.contains(&dir) {
            list.push(dir.clone());
        }
        entry.0.push(dir);
    }
    for (dirs, base, foreign) in objects.into_values() {
        for kind in [RootKind::Partial, RootKind::Layout] {
            if foreign || !base.contains(&kind) {
                out.open.extend(dirs.iter().map(|d| (d.clone(), kind)));
            }
        }
    }
    for d in out.partials.iter().chain(&out.layouts) {
        if !out.all.contains(d) {
            out.all.push(d.clone());
        }
    }
    out
}

fn join(root: &str, dir: &str) -> String {
    let dir = dir.trim_matches('/');
    let dir = dir.strip_prefix("./").unwrap_or(dir);
    if dir.is_empty() || dir == "." {
        root.to_string()
    } else {
        format!("{root}/{dir}")
    }
}

fn with_dir(files: &[String], dir: &str) -> Vec<String> {
    let marker = format!("/Resources/Private/{dir}/");
    files
        .iter()
        .filter(|f| f.contains(&marker))
        .cloned()
        .collect()
}

fn build_index(project: &Project) -> Result<Index, Error> {
    let mut exts = Vec::new();
    for path in crate::index::find(project, "**/composer.json", 2000) {
        let Some(root) = path.strip_suffix("/composer.json") else {
            continue;
        };
        let Ok(info) = project
            .read_file(&path)
            .map_err(|_| ())
            .and_then(|t| parse_composer(&t).map_err(|_| ()))
        else {
            continue;
        };
        let psr4: Vec<(String, String)> = info
            .psr4
            .iter()
            .map(|n| (n.prefix.clone(), join(root, &n.dir)))
            .collect();
        if info.is_typo3_extension() || !psr4.is_empty() {
            exts.push(Ext {
                root: root.to_string(),
                is_ext: info.is_typo3_extension(),
                psr4,
            });
        }
    }
    exts.sort_by(|a, b| a.root.cmp(&b.root));
    let mut extra: Vec<(String, String)> = Vec::new();
    for path in crate::index::find(project, "**/ext_localconf.php", 2000) {
        if let Ok(src) = project.read_file(&path) {
            for pair in parse_localconf(&src) {
                if !extra.contains(&pair) {
                    extra.push(pair);
                }
            }
        }
    }
    let files = |glob: &str| -> Vec<String> {
        let mut v = crate::index::find(project, glob, 20000);
        v.sort();
        v
    };
    let vh_files = files("**/ViewHelpers/**/*ViewHelper.php");
    let private_html = files("**/Resources/Private/**/*.html");
    let partials = with_dir(&private_html, "Partials");
    let layouts = with_dir(&private_html, "Layouts");
    let mut html_suffixes = HashSet::new();
    for f in &private_html {
        for (i, _) in f.match_indices('/') {
            html_suffixes.insert(f[i + 1..].to_string());
        }
    }
    let ts = typoscript_roots(project);
    let modules = files("**/Configuration/Backend/Modules.php");
    let backend_exts = modules
        .iter()
        .filter_map(|f| f.strip_suffix("/Configuration/Backend/Modules.php"))
        .map(str::to_string)
        .collect();
    Ok(Index {
        html_suffixes,
        private_html,
        ts_partials: ts.partials,
        ts_layouts: ts.layouts,
        ts_open: ts.open,
        ts_all: ts.all,
        backend_exts,
        exts,
        extra,
        vh_files,
        partials,
        layouts,
    })
}

/// Index cached per project root and `Project::generation` (API 1.18). An editor call gets the
/// cached index, possibly stale, or `NotFound` before the first build (see `crate::index`).
pub(crate) fn cached_index(project: &Project) -> Result<Rc<Index>, Error> {
    crate::index::cached("fluid", project, |p| build_index(p).ok())
        .ok_or_else(|| Error::NotFound("the Fluid index is not built yet".into()))
}

/// PHP single or double quoted string at the start of `s`: `(value, rest)`.
/// `\\` becomes `\` and `\'` or `\"` become the quote.
pub(crate) fn quoted(s: &str) -> Option<(String, &str)> {
    let q = s.chars().next().filter(|c| matches!(c, '\'' | '"'))?;
    let mut out = String::new();
    let mut chars = s[1..].char_indices();
    while let Some((i, c)) = chars.next() {
        if c == '\\' {
            match chars.next() {
                Some((_, n)) if n == '\\' || n == q => out.push(n),
                Some((_, n)) => {
                    out.push('\\');
                    out.push(n);
                }
                None => return None,
            }
        } else if c == q {
            return Some((out, &s[1 + i + 1..]));
        } else {
            out.push(c);
        }
    }
    None
}

/// The `(prefix, namespaces)` of one `['namespaces']['prefix'] = ...` assignment.
fn localconf_entry(rest: &str) -> Option<(String, Vec<String>)> {
    let rest = rest
        .strip_prefix(['\'', '"'])?
        .strip_prefix(']')?
        .trim_start()
        .strip_prefix('[')?;
    let (prefix, rest) = quoted(rest.trim_start())?;
    let rest = rest.trim_start().strip_prefix(']')?.trim_start();
    let rest = rest.strip_prefix("[]").map_or(rest, str::trim_start);
    let rest = rest.strip_prefix('=')?.trim_start();
    if rest.starts_with('=') || rest.starts_with('>') {
        return None;
    }
    if let Some((one, _)) = quoted(rest) {
        return Some((prefix, vec![one]));
    }
    let mut rest = rest
        .strip_prefix('[')
        .or_else(|| rest.strip_prefix("array("))?;
    let mut list = Vec::new();
    loop {
        rest = rest.trim_start_matches(|c: char| c.is_whitespace() || c == ',');
        if rest.is_empty() || rest.starts_with([']', ')']) {
            break;
        }
        if let Some((s, r)) = quoted(rest) {
            list.push(s);
            rest = r;
        } else if let Some(i) = rest.find([',', ']', ')']) {
            rest = &rest[i..]; // not a string literal (for example `Foo::class`): skip it
        } else {
            break;
        }
    }
    Some((prefix, list))
}

/// `(prefix, php namespace)` pairs declared in an `ext_localconf.php` text, in source order.
/// Reads `...['namespaces']['p'] = ['A\B', ...]` (short or `array()` syntax) and `= 'A\B'`
/// or `[] = 'A\B'`. shortcut: other shapes (a whole `'namespaces' => [...]` array) are not read.
pub(crate) fn parse_localconf(src: &str) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for (pos, key) in src.match_indices("namespaces") {
        let before = &src[..pos];
        if !before.ends_with(['\'', '"']) || !before[..pos - 1].ends_with('[') {
            continue;
        }
        if let Some((prefix, list)) = localconf_entry(&src[pos + key.len()..]) {
            out.extend(list.into_iter().map(|ns| (prefix.clone(), ns)));
        }
    }
    out
}

impl Index {
    /// Absolute class files the PHP class `class` may live in, by PSR-4 (not checked for existence).
    pub(crate) fn class_files(&self, class: &str) -> Vec<String> {
        let mut out = Vec::new();
        for e in &self.exts {
            for (prefix, dir) in &e.psr4 {
                if let Some(rest) = class.strip_prefix(prefix.as_str()) {
                    out.push(format!("{dir}/{}.php", rest.replace('\\', "/")));
                }
            }
        }
        out
    }

    /// Directories of the PHP namespace `ns` inside the project's PSR-4 trees.
    fn namespace_dirs(&self, ns: &str) -> Vec<String> {
        let full = format!("{}\\", ns.trim_end_matches('\\'));
        let mut out = Vec::new();
        for e in &self.exts {
            for (prefix, dir) in &e.psr4 {
                if let Some(rest) = full.strip_prefix(prefix.as_str()) {
                    out.push(join(dir, &rest.replace('\\', "/")));
                }
            }
        }
        out
    }

    /// Extension folders, the one containing `path` first, then the others.
    /// Whether the extension that owns `path` has files under `Resources/Private/<dir>/`.
    fn own_has_dir(&self, path: &str, dir: &str) -> bool {
        let list = if dir == "Partials" {
            &self.partials
        } else {
            &self.layouts
        };
        self.roots_for(path)
            .first()
            .filter(|own| path.starts_with(&format!("{own}/")))
            .is_some_and(|own| {
                let prefix = format!("{own}/Resources/Private/{dir}/");
                list.iter().any(|f| f.starts_with(&prefix))
            })
    }

    /// True when a `kind` reference of the template `path` may resolve in roots outside the
    /// project, so a missing name proves nothing: the template sits under a root of an object
    /// that takes that kind from elsewhere (see [`TsRoots::open`]), or it sits neither in the
    /// standard `Resources/Private/{Templates,Partials,Layouts}/` folders nor under a TypoScript
    /// root (a mail, a third-party override whose roots come from PHP or a vendor constant), or
    /// it belongs to a backend module and names a core backend layout or partial.
    fn roots_unknown(&self, path: &str, kind: RootKind, name: &str) -> bool {
        let under = |d: &str| path.strip_prefix(d).is_some_and(|r| r.starts_with('/'));
        if self.ts_open.iter().any(|(d, k)| *k == kind && under(d)) {
            return true;
        }
        let Some(own) = self.roots_for(path).into_iter().next().filter(|o| under(o)) else {
            return false;
        };
        let rel = &path[own.len() + 1..];
        let standard = ["Templates", "Partials", "Layouts"]
            .iter()
            .any(|d| rel.starts_with(&format!("Resources/Private/{d}/")));
        if !standard && !self.ts_all.iter().any(|d| under(d)) {
            return true;
        }
        let core: &[&str] = match kind {
            RootKind::Layout => &CORE_BACKEND_LAYOUTS,
            _ => &CORE_BACKEND_PARTIALS,
        };
        self.backend_exts.iter().any(|e| e == own) && core.contains(&ucfirst(name).as_str())
    }

    fn roots_for(&self, path: &str) -> Vec<&str> {
        let own = self
            .exts
            .iter()
            .filter(|e| {
                e.is_ext
                    && path
                        .strip_prefix(e.root.as_str())
                        .is_some_and(|r| r.starts_with('/'))
            })
            .max_by_key(|e| e.root.len())
            .map(|e| e.root.as_str());
        let mut out: Vec<&str> = own.into_iter().collect();
        out.extend(
            self.exts
                .iter()
                .filter(|e| e.is_ext && Some(e.root.as_str()) != own)
                .map(|e| e.root.as_str()),
        );
        out
    }

    /// Candidate files of `name` in `Resources/Private/<dir>` (`Partials` or `Layouts`).
    fn resource_files(&self, from: &str, dir: &str, name: &str) -> Vec<String> {
        if name.is_empty() || name.split('/').any(|s| s == ".." || s.is_empty()) {
            return Vec::new();
        }
        let ts = if dir == "Partials" {
            &self.ts_partials
        } else {
            &self.ts_layouts
        };
        let name = ucfirst(name);
        self.roots_for(from)
            .into_iter()
            .map(|r| format!("{r}/Resources/Private/{dir}/{name}.html"))
            .chain(ts.iter().map(|r| format!("{r}/{name}.html")))
            .collect()
    }

    /// Directories a component namespace `ns` takes templates from: its PSR-4 folders, and the
    /// folder of its class file when `ns` names a `ComponentCollection` class.
    fn component_dirs(&self, ns: &str) -> Vec<String> {
        let mut out = self.namespace_dirs(ns);
        for f in self.class_files(ns.trim_end_matches('\\')) {
            if let Some((dir, _)) = f.rsplit_once('/') {
                out.push(dir.to_string());
            }
        }
        out
    }
}

/// `name` with an upper case first letter, as Fluid resolves partial and layout names
/// (`TemplatePaths::getPartialPathAndFilename()`): `list/Row` is `List/Row.html`.
fn ucfirst(name: &str) -> String {
    let mut c = name.chars();
    c.next()
        .map(|f| f.to_uppercase().chain(c).collect())
        .unwrap_or_default()
}

/// A Fluid template: HTML under `/Resources/Private/` or one that declares a namespace.
fn is_fluid_template(doc: &Document) -> bool {
    doc.language == "html"
        && (doc.path.contains("/Resources/Private/")
            || doc.text.contains("xmlns:f=")
            || doc.text.contains("{namespace "))
}

/// True when `prefix` maps to the Fluid standalone ViewHelpers.
pub(crate) fn is_fluid(ns: &Namespaces, prefix: &str) -> bool {
    ns.get(prefix)
        .iter()
        .any(|n| n == "TYPO3Fluid\\Fluid\\ViewHelpers")
}

/// The project and its index, for a Fluid template inside a project.
pub(crate) struct Ctx {
    pub(crate) project: Project,
    pub(crate) index: Rc<Index>,
}

impl Ctx {
    pub(crate) fn of(doc: &Document) -> Option<Ctx> {
        if !is_fluid_template(doc) {
            return None;
        }
        let project = host::project_of(&doc.path)?;
        let index = cached_index(&project).ok()?;
        Some(Ctx { project, index })
    }

    /// Namespaces valid in `src`: defaults, project-wide, then the template's own.
    pub(crate) fn namespaces(&self, src: &str) -> Namespaces {
        let configured = crate::settings::fluid_namespaces();
        let extra: Vec<(&str, &str)> = self
            .index
            .extra
            .iter()
            .map(|(a, b)| (a.as_str(), b.as_str()))
            .chain(configured.iter().map(|(a, b)| (a.as_str(), b.as_str())))
            .collect();
        Namespaces::resolve(src, &extra)
    }

    /// Whether the file exists, from the cached project listing (no host call).
    fn exists(&self, path: &str) -> bool {
        crate::index::contains(&self.project, path)
    }

    fn existing(&self, paths: Vec<String>) -> Vec<String> {
        paths.into_iter().filter(|p| self.exists(p)).collect()
    }

    /// Files a partial or layout `name` of the template `from` resolves to: the one of the
    /// template's own extension when it exists (Fluid renders that one), else every candidate,
    /// since the roots in use are unknown.
    fn resolved(&self, from: &str, dir: &str, name: &str) -> Vec<String> {
        let files = self.existing(self.index.resource_files(from, dir, name));
        let own = self
            .index
            .roots_for(from)
            .into_iter()
            .next()
            .filter(|o| from.starts_with(&format!("{o}/")))
            .map(|o| format!("{o}/Resources/Private/{dir}/"));
        match files
            .iter()
            .find(|f| own.as_ref().is_some_and(|o| f.starts_with(o)))
        {
            Some(f) => vec![f.clone()],
            None => files,
        }
    }

    /// Component templates of a usage in a component namespace that exist.
    fn component_files(&self, u: &ViewHelperUsage, ns: &Namespaces) -> Vec<String> {
        let rels = component_templates(&u.name);
        let files = ns
            .get(&u.prefix)
            .iter()
            .filter(|p| is_component_ns(p))
            .flat_map(|p| self.index.component_dirs(p))
            .flat_map(|d| rels.iter().map(move |r| format!("{d}/{r}")))
            .collect();
        self.existing(files)
    }

    /// Class files of a ViewHelper usage that exist.
    pub(crate) fn class_files(&self, u: &ViewHelperUsage, ns: &Namespaces) -> Vec<String> {
        let mut files: Vec<String> = u
            .class_candidates(ns)
            .iter()
            .flat_map(|c| self.index.class_files(c))
            .collect();
        let mut seen = HashSet::new();
        files.retain(|f| seen.insert(f.clone()));
        self.existing(files)
    }
}

/// True for a namespace that holds Fluid components: not a `ViewHelpers` namespace.
fn is_component_ns(php: &str) -> bool {
    !php.is_empty() && !php.split('\\').any(|s| s == "ViewHelpers")
}

/// `molecule.teaser` as the template names `Molecule/Teaser/Teaser.html` and `Molecule/Teaser.html`.
fn component_templates(name: &str) -> Vec<String> {
    let segs: Vec<String> = name
        .split('.')
        .map(|seg| {
            let mut c = seg.chars();
            c.next()
                .map(|f| f.to_uppercase().chain(c).collect())
                .unwrap_or_default()
        })
        .collect();
    let path = segs.join("/");
    vec![
        format!("{path}/{}.html", segs.last().map_or("", String::as_str)),
        format!("{path}.html"),
    ]
}

/// Component name of a template path relative to its root: `Molecule/Teaser/Teaser.html` and
/// `Molecule/Teaser.html` both give `molecule.teaser`.
fn component_name(rel: &str) -> Option<String> {
    let mut segs: Vec<&str> = rel.strip_suffix(".html")?.split('/').collect();
    let n = segs.len();
    if n >= 2 && segs[n - 1] == segs[n - 2] {
        segs.pop();
    }
    let lower = |s: &str| {
        let mut c = s.chars();
        c.next()
            .map(|f| f.to_lowercase().chain(c).collect::<String>())
            .unwrap_or_default()
    };
    (!segs.iter().any(|s| s.is_empty()))
        .then(|| segs.into_iter().map(lower).collect::<Vec<_>>().join("."))
}

/// Names of the parameters a component template requires: `<fc:param name=".." required>` and
/// `<f:argument name=".." optional="false"/>`. shortcut: matched by tag name for any prefix.
fn required_params(src: &str) -> Vec<String> {
    let value = |u: &ViewHelperUsage, name: &str| -> Option<String> {
        u.arguments.iter().find(|a| a.name == name).map(|a| {
            a.value
                .clone()
                .map_or(String::new(), |v| src[v].to_string())
        })
    };
    find_viewhelpers(src)
        .iter()
        .filter(|u| match u.name.as_str() {
            "param" => value(u, "required").is_some_and(|v| !matches!(v.as_str(), "false" | "0")),
            "argument" => value(u, "optional").is_some_and(|v| v == "false"),
            _ => false,
        })
        .filter_map(|u| value(u, "name"))
        .collect()
}

fn range_of(src: &str, r: &Bytes<usize>) -> Range {
    Range::new(text::position(src, r.start), text::position(src, r.end))
}

fn contains(r: &Bytes<usize>, offset: usize) -> bool {
    r.start <= offset && offset <= r.end
}

fn at_start(path: String) -> Location {
    Location {
        path,
        range: Range::default(),
    }
}

/// Go to Definition on a ViewHelper name, a partial, a layout or a section name.
pub fn definition_at(doc: &Document, at: Position) -> Vec<Location> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(ctx) = Ctx::of(doc) else {
        return Vec::new();
    };
    let ns = ctx.namespaces(&doc.text);
    let usages = find_viewhelpers(&doc.text);
    if let Some(u) = usages.iter().find(|u| contains(&u.range, offset)) {
        let mut files = ctx.class_files(u, &ns);
        files.extend(ctx.component_files(u, &ns));
        return files.into_iter().map(at_start).collect();
    }
    let Some(r) = find_references(&doc.text, &ns)
        .into_iter()
        .find(|r| contains(&r.range, offset))
    else {
        return Vec::new();
    };
    match r.kind {
        RefKind::Partial => ctx
            .resolved(&doc.path, "Partials", &r.name)
            .into_iter()
            .map(at_start)
            .collect(),
        RefKind::Layout => ctx
            .resolved(&doc.path, "Layouts", &r.name)
            .into_iter()
            .map(at_start)
            .collect(),
        RefKind::Section => {
            let partial = usages
                .iter()
                .find(|u| {
                    u.arguments
                        .iter()
                        .any(|a| a.name == "section" && a.value.as_ref() == Some(&r.range))
                })
                .and_then(|u| {
                    u.arguments
                        .iter()
                        .find(|a| a.name == "partial" && a.literal)
                })
                .and_then(|a| a.value.clone())
                .map(|v| doc.text[v].to_string());
            let sources: Vec<(String, String)> = match partial {
                None => vec![(doc.path.clone(), doc.text.clone())],
                Some(p) => ctx
                    .resolved(&doc.path, "Partials", &p)
                    .into_iter()
                    .filter_map(|f| ctx.project.read_file(&f).ok().map(|t| (f, t)))
                    .collect(),
            };
            sources
                .into_iter()
                .flat_map(|(path, src)| {
                    let sections = find_sections(&src, &ctx.namespaces(&src));
                    sections
                        .into_iter()
                        .filter(|s| s.name == r.name)
                        .map(|s| Location {
                            range: range_of(&src, &s.range),
                            path: path.clone(),
                        })
                        .collect::<Vec<_>>()
                })
                .collect()
        }
    }
}

/// What the caret is completing.
enum Want {
    /// ViewHelper name after `prefix:`; the name starts at byte `start`.
    Name { prefix: String, start: usize },
    /// Partial, layout or section name starting at byte `start`; `partial` is the literal
    /// partial argument of the same ViewHelper, if any.
    Ref {
        kind: RefKind,
        start: usize,
        partial: Option<String>,
    },
    /// Variable name after `{`, starting at byte `start`.
    Variable { start: usize },
}

pub(crate) fn is_ident(c: char) -> bool {
    c.is_ascii_alphanumeric() || c == '_'
}

/// Literal value of argument `arg` (`arg="v"` or `arg: 'v'`) in `window`.
fn literal_arg(window: &str, arg: &str) -> Option<String> {
    for (i, _) in window.match_indices(arg) {
        if window[..i].ends_with(is_ident) {
            continue;
        }
        let rest = window[i + arg.len()..].trim_start();
        let Some(rest) = rest.strip_prefix(['=', ':']) else {
            continue;
        };
        if let Some((v, _)) = quoted(rest.trim_start()) {
            return Some(v);
        }
    }
    None
}

fn want(whole: &str, offset: usize, ns: &Namespaces) -> Option<Want> {
    let before = &whole[..offset];
    // `<p:`, `</p:`, `{p:` and `-> p:`
    let tok_start = before
        .rfind(|c: char| !(is_ident(c) || c == '.' || c == ':'))
        .map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        });
    let tok = &before[tok_start..];
    if let Some((prefix, name)) = tok.split_once(':')
        && !prefix.is_empty()
        && prefix.chars().all(is_ident)
        && !name.contains(':')
    {
        let lead = &before[..tok_start];
        if lead.ends_with(['<', '{']) || lead.ends_with("</") || lead.trim_end().ends_with("->") {
            return Some(Want::Name {
                prefix: prefix.to_string(),
                start: tok_start + prefix.len() + 1,
            });
        }
    }
    // `partial="..`, `section: '..`, `<f:layout name="..`
    if let Some(q) = before.rfind(['"', '\''])
        && before[q + 1..]
            .chars()
            .all(|c| is_ident(c) || matches!(c, '/' | '.' | '-'))
    {
        let pre = before[..q].trim_end().strip_suffix(['=', ':']);
        let arg = pre.map(|p| {
            let p = p.trim_end();
            &p[p.rfind(|c: char| !is_ident(c)).map_or(0, |i| i + 1)..]
        });
        let kind = match arg {
            Some("partial") => Some(RefKind::Partial),
            Some("section") => Some(RefKind::Section),
            Some("name") => {
                let open = before[..q].rfind(['<', '{']).map(|i| &before[i + 1..q]);
                open.and_then(|h| h.trim_start_matches('/').split_once(':'))
                    .filter(|(p, rest)| {
                        is_fluid(ns, p)
                            && rest.split(|c: char| !(is_ident(c) || c == '.')).next()
                                == Some("layout")
                    })
                    .map(|_| RefKind::Layout)
            }
            _ => None,
        };
        if let Some(kind) = kind {
            let open = before.rfind(['<', '{']).unwrap_or(0);
            let close = whole[offset..]
                .find(['>', '}'])
                .map_or(whole.len(), |i| offset + i);
            return Some(Want::Ref {
                kind,
                start: q + 1,
                partial: literal_arg(&whole[open..close], "partial"),
            });
        }
    }
    // `{var`
    let brace = before.rfind('{')?;
    let word = &before[brace + 1..];
    (word.chars().all(is_ident) && !before[..brace].ends_with('{'))
        .then_some(Want::Variable { start: brace + 1 })
}

fn item(
    label: &str,
    detail: &str,
    kind: CompletionKind,
    replace: Range,
    sort: &str,
) -> CompletionItem {
    let mut i = CompletionItem::new(label, kind);
    i.detail = Some(detail.to_string());
    i.replace = Some(replace);
    i.sort_text = Some(format!("{sort}{label}"));
    i
}

/// `Format/DateViewHelper.php` becomes `format.date`.
fn viewhelper_name(rel: &str) -> Option<String> {
    let stem = rel.strip_suffix("ViewHelper.php")?;
    let last = stem.rsplit('/').next().unwrap_or(stem);
    if stem.is_empty() || last.is_empty() || last.starts_with("Abstract") {
        return None;
    }
    let lower = |s: &str| {
        let mut c = s.chars();
        c.next()
            .map(|f| f.to_lowercase().chain(c).collect::<String>())
            .unwrap_or_default()
    };
    Some(stem.split('/').map(lower).collect::<Vec<_>>().join("."))
}

/// Names of `dir`'s resources, `Partials/Sub/Item.html` becoming `Sub/Item`, own extension first.
fn resource_names(
    ctx: &Ctx,
    from: &str,
    dir: &str,
    files: &[String],
) -> Vec<(String, String, bool)> {
    let own = ctx.index.roots_for(from).first().copied();
    let marker = format!("/Resources/Private/{dir}/");
    let mut out: Vec<(String, String, bool)> = Vec::new();
    let mut seen: HashSet<&str> = HashSet::new();
    for f in files {
        let Some((root, rel)) = f.split_once(&marker) else {
            continue;
        };
        let Some(name) = rel.strip_suffix(".html") else {
            continue;
        };
        if !seen.insert(name) {
            continue;
        }
        let is_own = own == Some(root);
        out.push((
            name.to_string(),
            root.rsplit('/').next().unwrap_or(root).to_string(),
            is_own,
        ));
    }
    out
}

/// Completion for ViewHelper names, partial, layout and section names and variables.
pub fn completion(doc: &Document, at: Position, _trigger: Option<&str>) -> Vec<CompletionItem> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(ctx) = Ctx::of(doc) else {
        return Vec::new();
    };
    let ns = ctx.namespaces(&doc.text);
    let Some(w) = want(&doc.text, offset, &ns) else {
        return Vec::new();
    };
    let start = match &w {
        Want::Name { start, .. } | Want::Ref { start, .. } | Want::Variable { start } => *start,
    };
    let typed = doc.text[start..offset].to_lowercase();
    let replace = Range::new(text::position(&doc.text, start), at);
    let mut items: Vec<CompletionItem> = Vec::new();
    match w {
        Want::Name { prefix, .. } => {
            if is_fluid(&ns, &prefix) {
                for n in CORE {
                    items.push(item(n, "core", CompletionKind::Function, replace, "1"));
                }
            }
            let mut names: Vec<(String, String)> = Vec::new();
            for php in ns.get(&prefix).iter().filter(|p| !p.starts_with("TYPO3")) {
                for dir in ctx.index.namespace_dirs(php) {
                    for f in &ctx.index.vh_files {
                        let Some(name) =
                            f.strip_prefix(&format!("{dir}/")).and_then(viewhelper_name)
                        else {
                            continue;
                        };
                        if !names.iter().any(|(n, _)| *n == name) {
                            names.push((name, php.clone()));
                        }
                    }
                }
            }
            let root = ctx.project.root().unwrap_or_default();
            for php in ns.get(&prefix).iter().filter(|p| is_component_ns(p)) {
                for dir in ctx.index.component_dirs(php) {
                    let Some(rel_dir) = dir.strip_prefix(&format!("{root}/")) else {
                        continue;
                    };
                    let glob = format!("{rel_dir}/**/*.html");
                    for f in crate::index::find(&ctx.project, &glob, 1000) {
                        let name = f.strip_prefix(&format!("{dir}/")).and_then(component_name);
                        if let Some(name) = name
                            && !names.iter().any(|(n, _)| *n == name)
                        {
                            names.push((name, php.clone()));
                        }
                    }
                }
            }
            names.sort();
            for (n, php) in names {
                items.push(item(&n, &php, CompletionKind::Function, replace, "0"));
            }
        }
        Want::Ref { kind, partial, .. } => match kind {
            RefKind::Partial | RefKind::Layout => {
                let (dir, files) = if kind == RefKind::Partial {
                    ("Partials", &ctx.index.partials)
                } else {
                    ("Layouts", &ctx.index.layouts)
                };
                let mut names = resource_names(&ctx, &doc.path, dir, files);
                names.sort_by(|a, b| (!a.2, &a.0).cmp(&(!b.2, &b.0)));
                for (n, ext, own) in names {
                    let sort = if own { "0" } else { "1" };
                    items.push(item(&n, &ext, CompletionKind::File, replace, sort));
                }
                let ts = if kind == RefKind::Partial {
                    &ctx.index.ts_partials
                } else {
                    &ctx.index.ts_layouts
                };
                let mut seen: HashSet<String> = items.iter().map(|i| i.label.clone()).collect();
                for root in ts {
                    let root = format!("{root}/");
                    for f in &ctx.index.private_html {
                        let name = f.strip_prefix(&root).and_then(|r| r.strip_suffix(".html"));
                        if let Some(name) = name
                            && name.to_lowercase().starts_with(&typed)
                            && seen.insert(name.to_string())
                        {
                            items.push(item(
                                name,
                                "TypoScript",
                                CompletionKind::File,
                                replace,
                                "1",
                            ));
                        }
                    }
                }
            }
            RefKind::Section => {
                let sources: Vec<String> = match partial {
                    None => vec![doc.text.clone()],
                    Some(p) => ctx
                        .resolved(&doc.path, "Partials", &p)
                        .iter()
                        .filter_map(|f| ctx.project.read_file(f).ok())
                        .collect(),
                };
                for src in sources {
                    for s in find_sections(&src, &ctx.namespaces(&src)) {
                        if !items.iter().any(|i| i.label == s.name) {
                            items.push(item(
                                &s.name,
                                "section",
                                CompletionKind::Reference,
                                replace,
                                "0",
                            ));
                        }
                    }
                }
            }
        },
        Want::Variable { .. } => {
            for v in variables_at(&doc.text, offset, &ns) {
                items.push(item(&v, "variable", CompletionKind::Variable, replace, "0"));
            }
        }
    }
    items.retain(|i| i.label.to_lowercase().starts_with(&typed));
    items.truncate(MAX_ITEMS);
    items
}

fn diag(range: Range, severity: Severity, code: &str, message: String) -> Diagnostic {
    let mut d = Diagnostic::new(range, severity, message);
    d.code = Some(code.to_string());
    d
}

/// Missing partials and layouts (warnings) and unknown ViewHelpers in project namespaces (errors).
///
/// Nothing is reported when the project has no extension, for unresolvable prefixes, for core
/// namespaces, or for namespaces that are not a `ViewHelpers` namespace (Fluid components).
pub fn diagnostics(doc: &Document) -> Vec<Diagnostic> {
    let Some(ctx) = Ctx::of(doc) else {
        return Vec::new();
    };
    if !ctx.index.exts.iter().any(|e| e.is_ext) {
        return Vec::new();
    }
    let ns = ctx.namespaces(&doc.text);
    let mut out = Vec::new();
    for r in find_references(&doc.text, &ns) {
        let (dir, code, what, kind) = match r.kind {
            RefKind::Partial => (
                "Partials",
                "T3-FLD-MISSING-PARTIAL",
                "Partial",
                RootKind::Partial,
            ),
            RefKind::Layout => (
                "Layouts",
                "T3-FLD-MISSING-LAYOUT",
                "Layout",
                RootKind::Layout,
            ),
            RefKind::Section => continue,
        };
        if ctx.index.roots_unknown(&doc.path, kind, &r.name) {
            continue;
        }
        // A template whose own extension has no `Resources/Private/<dir>/` folder takes it from
        // roots set elsewhere (the core backend's `Module` layout, a controller's view
        // configuration): nothing to check against, so nothing is reported.
        if !ctx.index.own_has_dir(&doc.path, dir) {
            continue;
        }
        let files = ctx.index.resource_files(&doc.path, dir, &r.name);
        // shortcut: roots set in TypoScript (`partialRootPaths`) are unknown; a name that matches
        // the tail of any template file under `Resources/Private` counts as found.
        // The tail match applies only while no TypoScript root resolved.
        let ts_known = !ctx.index.ts_partials.is_empty() || !ctx.index.ts_layouts.is_empty();
        if !files.is_empty()
            && ctx.existing(files).is_empty()
            && (ts_known
                || !ctx
                    .index
                    .html_suffixes
                    .contains(&format!("{}.html", ucfirst(&r.name))))
        {
            out.push(diag(
                range_of(&doc.text, &r.range),
                Severity::Warning,
                code,
                format!("{what} not found: {}", r.name),
            ));
        }
    }
    for u in find_viewhelpers(&doc.text) {
        if ns.get(&u.prefix).iter().any(|p| is_component_ns(p))
            && let Some(file) = ctx.component_files(&u, &ns).first()
            && let Ok(tpl) = ctx.project.read_file(file)
        {
            let missing: Vec<String> = required_params(&tpl)
                .into_iter()
                .filter(|n| !u.arguments.iter().any(|a| a.name == *n))
                .collect();
            if !missing.is_empty() {
                out.push(diag(
                    range_of(&doc.text, &u.range),
                    Severity::Warning,
                    "T3-FLD-MISSING-PARAM",
                    format!("Missing required parameter: {}", missing.join(", ")),
                ));
            }
        }
        let namespaces = ns.get(&u.prefix);
        let known = !namespaces.is_empty()
            && namespaces.iter().all(|n| {
                n.split('\\').any(|s| s == "ViewHelpers") && !ctx.index.namespace_dirs(n).is_empty()
            });
        if known && ctx.class_files(&u, &ns).is_empty() {
            out.push(diag(
                range_of(&doc.text, &u.range),
                Severity::Error,
                "T3-FLD-UNKNOWN-VIEWHELPER",
                format!("Unknown ViewHelper: {}:{}", u.prefix, u.name),
            ));
        }
    }
    out.sort_by_key(|d| (d.range.start.line, d.range.start.character));
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    const PAGE: &str = "/p/packages/my_ext/Resources/Private/Templates/Page.html";

    fn composer(key: &str, psr4: &str) -> String {
        format!(
            r#"{{"name":"v/{key}","type":"typo3-cms-extension","extra":{{"typo3/cms":{{"extension-key":"{key}"}}}},"autoload":{{"psr-4":{{"{psr4}":"Classes/"}}}}}}"#
        )
    }

    fn project() -> MockHost {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        let m = "/p/packages/my_ext";
        let o = "/p/packages/other";
        mock.add_file(
            &format!("{m}/composer.json"),
            &composer("my_ext", "Acme\\\\MyExt\\\\"),
        );
        mock.add_file(
            &format!("{o}/composer.json"),
            &composer("other", "Acme\\\\Other\\\\"),
        );
        mock.add_file(
            &format!("{m}/ext_localconf.php"),
            "<?php\n$GLOBALS['TYPO3_CONF_VARS']['SYS']['fluid']['namespaces']['my'] = ['Acme\\MyExt\\ViewHelpers'];\n",
        );
        for f in [
            "Classes/ViewHelpers/Format/DateViewHelper.php",
            "Classes/ViewHelpers/BoxViewHelper.php",
            "Classes/ViewHelpers/AbstractBaseViewHelper.php",
        ] {
            mock.add_file(&format!("{m}/{f}"), "<?php\n");
        }
        for f in [
            "Partials/Card.html",
            "Partials/Sub/Item.html",
            "Layouts/Main.html",
            "Templates/Page.html",
        ] {
            mock.add_file(&format!("{m}/Resources/Private/{f}"), "x");
        }
        mock.add_file(
            &format!("{o}/Resources/Private/Partials/Card.html"),
            "<f:section name=\"Other\">x</f:section>",
        );
        mock.add_file(
            &format!("{o}/Resources/Private/Partials/OnlyOther.html"),
            "<f:section name=\"Head\">x</f:section>",
        );
        mock
    }

    fn doc(text: &str) -> Document {
        Document {
            path: PAGE.into(),
            language: "html".into(),
            version: 1,
            text: text.into(),
        }
    }

    /// Cursor marker `|` in `src`; returns the document and the position.
    fn at(src: &str) -> (Document, Position) {
        let off = src.find('|').expect("marker");
        let text = src.replacen('|', "", 1);
        let pos = text::position(&text, off);
        (doc(&text), pos)
    }

    fn paths(locs: &[Location]) -> Vec<&str> {
        locs.iter().map(|l| l.path.as_str()).collect()
    }

    fn labels(items: &[CompletionItem]) -> Vec<&str> {
        items.iter().map(|i| i.label.as_str()).collect()
    }

    const DATE: &str = "/p/packages/my_ext/Classes/ViewHelpers/Format/DateViewHelper.php";
    const BOX: &str = "/p/packages/my_ext/Classes/ViewHelpers/BoxViewHelper.php";

    #[test]
    fn ns1_localconf_short_and_long_arrays_and_several_namespaces() {
        let src = r#"<?php
$GLOBALS['TYPO3_CONF_VARS']['SYS']['fluid']['namespaces']['a'] = ['A\B\ViewHelpers', 'A\C\ViewHelpers'];
$GLOBALS["TYPO3_CONF_VARS"]["SYS"]["fluid"]["namespaces"]["b"] = array(
    'D\E\ViewHelpers',
);
$GLOBALS['TYPO3_CONF_VARS']['SYS']['fluid']['namespaces']['c'][] = 'F\G\ViewHelpers';
$GLOBALS['TYPO3_CONF_VARS']['SYS']['other']['x'] = ['no'];
"#;
        let got = parse_localconf(src);
        let want: Vec<(String, String)> = [
            ("a", "A\\B\\ViewHelpers"),
            ("a", "A\\C\\ViewHelpers"),
            ("b", "D\\E\\ViewHelpers"),
            ("c", "F\\G\\ViewHelpers"),
        ]
        .iter()
        .map(|(a, b)| (a.to_string(), b.to_string()))
        .collect();
        assert_eq!(got, want);
    }

    #[test]
    fn ns1_double_backslashes_in_php_strings_are_unescaped() {
        let src = "$GLOBALS['TYPO3_CONF_VARS']['SYS']['fluid']['namespaces']['a'] = ['A\\\\B\\\\ViewHelpers'];";
        assert_eq!(
            parse_localconf(src),
            vec![("a".to_string(), "A\\B\\ViewHelpers".to_string())]
        );
    }

    #[test]
    fn ns1_definition_resolves_project_wide_prefix_without_declaration() {
        let _m = project();
        let (d, p) = at("<my:format.da|te value=\"x\"/>");
        assert_eq!(paths(&definition_at(&d, p)), [DATE]);
    }

    #[test]
    fn fn4_namespaces_from_settings_resolve_like_project_namespaces() {
        let m = project();
        let gadget = "/p/packages/other/Classes/ViewHelpers/GadgetViewHelper.php";
        m.add_file(gadget, "<?php\n");
        let (d, p) = at("<ws:gadg|et/>");
        assert!(definition_at(&d, p).is_empty());
        m.set_setting("fluidNamespaces", r#"["ws = Acme\\Other\\ViewHelpers"]"#);
        assert_eq!(paths(&definition_at(&d, p)), [gadget]);
    }

    #[test]
    fn ns1_template_declaration_wins_over_project_namespace() {
        let _m = project();
        let (d, p) = at("{namespace my=Acme\\Other\\ViewHelpers}\n<my:bo|x/>");
        assert!(
            definition_at(&d, p).is_empty(),
            "Other has no BoxViewHelper"
        );
    }

    #[test]
    fn ns1_namespaces_are_cached_per_generation() {
        let m = project();
        let (d, p) = at("<my:new|er/>");
        assert!(definition_at(&d, p).is_empty());
        m.add_file(
            "/p/packages/my_ext/Classes/ViewHelpers/NewerViewHelper.php",
            "<?php",
        );
        let project_ = host::project_of(PAGE).unwrap();
        let first = cached_index(&project_).unwrap();
        assert!(
            !first
                .vh_files
                .iter()
                .any(|f| f.ends_with("Newer") || f.ends_with("NewerViewHelper.php"))
        );
        m.bump_project_generation("/p");
        let project_ = host::project_of(PAGE).unwrap();
        let second = cached_index(&project_).unwrap();
        assert!(
            second
                .vh_files
                .iter()
                .any(|f| f.ends_with("NewerViewHelper.php"))
        );
    }

    #[test]
    fn def1_tag_inline_and_pipe_forms_go_to_the_class_file() {
        let _m = project();
        for src in ["<my:bo|x/>", "{my:bo|x(a: 1)}", "{foo -> my:bo|x()}"] {
            let (d, p) = at(src);
            assert_eq!(paths(&definition_at(&d, p)), [BOX], "{src}");
        }
    }

    #[test]
    fn def1_nested_names_use_subfolders_and_unknown_gives_nothing() {
        let _m = project();
        let (d, p) = at("<my:nope|/>");
        assert!(definition_at(&d, p).is_empty());
        let (d, p) = at("<f:format.ht|ml/>");
        assert!(definition_at(&d, p).is_empty());
    }

    #[test]
    fn def2_partial_goes_to_the_own_extension_file_else_to_the_others() {
        let m = project();
        let (d, p) = at("<f:render partial=\"Ca|rd\" arguments=\"{}\"/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/my_ext/Resources/Private/Partials/Card.html"]
        );
        m.add_file(
            "/p/packages/other/Resources/Private/Partials/Only.html",
            "x",
        );
        m.bump_project_generation("/p");
        let (d, p) = at("<f:render partial=\"On|ly\"/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/other/Resources/Private/Partials/Only.html"]
        );
    }

    #[test]
    fn def2_partial_in_subfolder_and_inline_form() {
        let _m = project();
        let (d, p) = at("{f:render(partial: 'Sub/It|em', arguments: {a: 1})}");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/my_ext/Resources/Private/Partials/Sub/Item.html"]
        );
    }

    #[test]
    fn def2_layout_goes_to_the_layout_file() {
        let _m = project();
        let (d, p) = at("<f:layout name=\"Ma|in\"/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/my_ext/Resources/Private/Layouts/Main.html"]
        );
    }

    #[test]
    fn def2_section_goes_to_the_definition_in_the_same_file() {
        let _m = project();
        let src = "<f:section name=\"Body\">a</f:section>\n<f:render section=\"Bo|dy\"/>";
        let (d, p) = at(src);
        let got = definition_at(&d, p);
        assert_eq!(paths(&got), [PAGE]);
        assert_eq!(
            got[0].range.start,
            Position {
                line: 0,
                character: 17
            }
        );
        assert_eq!(
            got[0].range.end,
            Position {
                line: 0,
                character: 21
            }
        );
    }

    #[test]
    fn def2_section_with_partial_goes_into_that_partial() {
        let _m = project();
        let (d, p) = at("<f:render partial=\"OnlyOther\" section=\"He|ad\"/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/other/Resources/Private/Partials/OnlyOther.html"]
        );
    }

    #[test]
    fn def_outside_fluid_templates_gives_nothing() {
        let _m = project();
        let text = "<my:box/>";
        let plain = Document {
            path: "/p/packages/my_ext/notes.html".into(),
            ..doc(text)
        };
        let p = Position {
            line: 0,
            character: 5,
        };
        assert!(definition_at(&plain, p).is_empty());
        let php = Document {
            language: "php".into(),
            ..doc(text)
        };
        assert!(definition_at(&php, p).is_empty());
    }

    #[test]
    fn cmp1_viewhelper_names_after_tag_inline_and_pipe_prefix() {
        let _m = project();
        for src in ["<my:|", "{my:|", "{foo -> my:|", "</my:|"] {
            let (d, p) = at(src);
            let got = completion(&d, p, None);
            assert_eq!(labels(&got), ["box", "format.date"], "{src}");
        }
        let (d, p) = at("<my:fo|");
        let got = completion(&d, p, None);
        assert_eq!(labels(&got), ["format.date"]);
        assert_eq!(got[0].replace.unwrap().start.character, 4);
    }

    #[test]
    fn cmp1_core_names_are_offered_for_f_and_labelled_core() {
        let _m = project();
        let (d, p) = at("<f:|");
        let got = completion(&d, p, None);
        assert!(labels(&got).contains(&"format.html"));
        assert!(labels(&got).contains(&"security.ifAuthenticated"));
        assert!(got.iter().all(|i| i.detail.as_deref() == Some("core")));
        let (d, p) = at("<zz:|");
        assert!(completion(&d, p, None).is_empty());
    }

    #[test]
    fn cmp1_partial_layout_and_section_names() {
        let _m = project();
        let (d, p) = at("<f:render partial=\"|\"/>");
        let got = completion(&d, p, None);
        assert_eq!(labels(&got), ["Card", "Sub/Item", "OnlyOther"]);
        let (d, p) = at("{f:render(partial: 'Su|')}");
        assert_eq!(labels(&completion(&d, p, None)), ["Sub/Item"]);
        let (d, p) = at("<f:layout name=\"|\"/>");
        assert_eq!(labels(&completion(&d, p, None)), ["Main"]);
        let (d, p) = at("<f:section name=\"A\"/><f:section name=\"B\"/><f:render section=\"|\"/>");
        assert_eq!(labels(&completion(&d, p, None)), ["A", "B"]);
        let (d, p) = at("<f:render partial=\"OnlyOther\"\n section=\"|\"/>");
        assert_eq!(labels(&completion(&d, p, None)), ["Head"]);
    }

    #[test]
    fn cmp1_variables_after_open_brace() {
        let _m = project();
        let (d, p) = at(
            "<f:for each=\"{x}\" as=\"item\"><f:variable name=\"total\" value=\"1\"/>{|}</f:for>",
        );
        let got = completion(&d, p, None);
        assert_eq!(labels(&got), ["item", "total"]);
        let (d, p) = at("<f:variable name=\"alpha\" value=\"1\"/>{al|");
        assert_eq!(labels(&completion(&d, p, None)), ["alpha"]);
    }

    #[test]
    fn cmp1_is_capped_at_200_items() {
        let m = project();
        for i in 0..250 {
            m.add_file(
                &format!("/p/packages/my_ext/Classes/ViewHelpers/N{i:03}ViewHelper.php"),
                "<?php",
            );
        }
        let (d, p) = at("<my:|");
        assert_eq!(completion(&d, p, None).len(), 200);
    }

    #[test]
    fn dgn1_missing_partial_and_layout_are_warnings() {
        let _m = project();
        let d = doc(
            "<f:layout name=\"Nope\"/><f:render partial=\"Gone\"/><f:render partial=\"Card\"/><f:layout name=\"Main\"/>",
        );
        let got = diagnostics(&d);
        let codes: Vec<_> = got.iter().map(|g| g.code.as_deref().unwrap()).collect();
        assert_eq!(codes, ["T3-FLD-MISSING-LAYOUT", "T3-FLD-MISSING-PARTIAL"]);
        assert!(got.iter().all(|g| g.severity == Severity::Warning));
        assert_eq!(got[1].range.start.character, 42);
        assert_eq!(got[1].range.end.character, 46);
    }

    #[test]
    fn dgn1_names_are_resolved_with_an_upper_case_first_letter_like_fluid() {
        let _m = project();
        // TemplatePaths::getPartialPathAndFilename() and getLayoutPathAndFilename() ucfirst().
        let d = doc(
            "<f:render partial=\"card\"/><f:layout name=\"main\"/><f:render partial=\"gone\"/>",
        );
        let got = diagnostics(&d);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].message.ends_with(": gone"), "{}", got[0].message);
    }

    #[test]
    fn dgn1_partials_and_layouts_from_other_template_roots_are_not_reported() {
        let m = project();
        m.add_file("/p/packages/my_ext/Resources/Private/Solr/Hit.html", "x");
        m.add_file(
            "/p/packages/other/Resources/Private/Layouts2/Wide.html",
            "x",
        );
        let d =
            doc("<f:render partial=\"Hit\"/><f:layout name=\"Wide\"/><f:render partial=\"Gone\"/>");
        let got = diagnostics(&d);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].code.as_deref(), Some("T3-FLD-MISSING-PARTIAL"));
    }

    #[test]
    fn dgn1_an_extension_without_its_own_layouts_folder_gets_no_layout_warning() {
        let m = project();
        // `other` has no Layouts folder: a backend module template takes `Module` from the core.
        let path = "/p/packages/other/Resources/Private/Templates/Mod/Index.html";
        m.add_file(path, "x");
        let d = Document {
            path: path.into(),
            ..doc("<f:layout name=\"Module\"/><f:render partial=\"Gone\"/>")
        };
        let got = diagnostics(&d);
        // `other` has a Partials folder, so the missing partial is still reported.
        let codes: Vec<_> = got.iter().filter_map(|g| g.code.as_deref()).collect();
        assert_eq!(codes, ["T3-FLD-MISSING-PARTIAL"], "{got:?}");
    }

    #[test]
    fn dgn1_dynamic_names_are_not_checked() {
        let _m = project();
        let d = doc("<f:render partial=\"{name}\"/>{f:render(partial: name)}");
        assert!(diagnostics(&d).is_empty());
    }

    #[test]
    fn dgn1_unknown_viewhelper_in_a_project_namespace_is_an_error() {
        let _m = project();
        let d = doc("<my:box/><my:format.date/><my:ghost a=\"1\"/>{my:phantom()}");
        let got = diagnostics(&d);
        let codes: Vec<_> = got.iter().map(|g| g.code.as_deref().unwrap()).collect();
        assert_eq!(
            codes,
            ["T3-FLD-UNKNOWN-VIEWHELPER", "T3-FLD-UNKNOWN-VIEWHELPER"]
        );
        assert!(got.iter().all(|g| g.severity == Severity::Error));
    }

    #[test]
    fn dgn1_no_false_positives_for_core_or_unresolvable_prefixes() {
        let _m = project();
        let d = doc(
            "<f:madeup/><core:madeup/><x:foo/><svg:rect/>{vendor:thing()}\n{namespace v=Vendor\\Elsewhere\\ViewHelpers}<v:foo/>",
        );
        assert!(diagnostics(&d).is_empty(), "{:?}", diagnostics(&d));
    }

    #[test]
    fn dgn1_component_namespaces_are_not_checked() {
        let _m = project();
        let d = doc("{namespace c=Acme\\MyExt\\Components}<c:button/>");
        assert!(diagnostics(&d).is_empty());
    }

    #[test]
    fn dgn1_without_known_extensions_nothing_is_reported() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        let d = doc("<f:render partial=\"Gone\"/><f:layout name=\"Nope\"/>");
        assert!(diagnostics(&d).is_empty());
    }

    #[test]
    fn dgn1_non_fluid_html_is_ignored() {
        let _m = project();
        let d = Document {
            path: "/p/packages/my_ext/notes.html".into(),
            ..doc("<f:render partial=\"Gone\"/>")
        };
        assert!(diagnostics(&d).is_empty());
    }

    /// Adds a TypoScript setup file and a constants file to the mock project.
    fn add_ts(m: &MockHost) {
        m.add_file(
            "/p/packages/my_ext/Configuration/TypoScript/setup.typoscript",
            "plugin.tx_x.view {\n  partialRootPaths.20 = EXT:other/Resources/Private/Custom/\n  partialRootPaths.30 = {$plugin.tx_x.view.partialRootPath}\n}\n\
             page.10 = FLUIDTEMPLATE\npage.10.layoutRootPaths.10 = EXT:other/Resources/Private/Frames/\n\
             lib.x.settings.view.partialRootPaths.5 = EXT:nope/Resources/Private/Lost/\n",
        );
        m.add_file(
            "/p/packages/my_ext/Configuration/TypoScript/constants.typoscript",
            "plugin.tx_x.view.partialRootPath = EXT:other/Resources/Private/ViaConstant/\n",
        );
        m.add_file(
            "/p/packages/other/Resources/Private/Custom/Teaser.html",
            "x",
        );
        m.add_file(
            "/p/packages/other/Resources/Private/ViaConstant/Hero.html",
            "x",
        );
        m.add_file("/p/packages/other/Resources/Private/Frames/Wide.html", "x");
    }

    #[test]
    fn fl4_the_own_extension_file_wins_like_fluid_resolves_it() {
        let m = project();
        // Another extension has the same partial and the same section: Fluid renders the own one.
        m.add_file(
            "/p/packages/other/Resources/Private/Partials/Card.html",
            "<f:section name=\"top\">x</f:section>",
        );
        m.add_file(
            "/p/packages/my_ext/Resources/Private/Partials/Card.html",
            "<f:section name=\"top\">x</f:section>",
        );
        let (d, p) = at("<f:render partial=\"card|\"/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/my_ext/Resources/Private/Partials/Card.html"]
        );
        let (d, p) = at("<f:render partial=\"Card\" section=\"t|op\"/>");
        assert_eq!(definition_at(&d, p).len(), 1);
    }

    #[test]
    fn fl4_partial_and_layout_definitions_use_typoscript_roots_and_constants() {
        let m = project();
        add_ts(&m);
        let (d, p) = at("<f:render partial=\"Tea|ser\"/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/other/Resources/Private/Custom/Teaser.html"]
        );
        let (d, p) = at("<f:render partial=\"He|ro\"/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/other/Resources/Private/ViaConstant/Hero.html"]
        );
        let (d, p) = at("<f:layout name=\"Wi|de\"/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/other/Resources/Private/Frames/Wide.html"]
        );
    }

    #[test]
    fn fl4_completion_offers_names_from_typoscript_roots() {
        let m = project();
        add_ts(&m);
        let (d, p) = at("<f:render partial=\"|\"/>");
        let got = completion(&d, p, None);
        let l = labels(&got);
        assert!(
            l.contains(&"Teaser") && l.contains(&"Hero") && l.contains(&"Card"),
            "{l:?}"
        );
        let (d, p) = at("<f:layout name=\"|\"/>");
        assert!(labels(&completion(&d, p, None)).contains(&"Wide"));
    }

    #[test]
    fn fl4_typoscript_roots_make_the_tail_match_stricter() {
        let m = project();
        m.add_file("/p/packages/my_ext/Resources/Private/Solr/Hit.html", "x");
        let d = doc("<f:render partial=\"Hit\"/>");
        assert!(diagnostics(&d).is_empty(), "no TypoScript root: tail match");
        add_ts(&m);
        m.bump_project_generation("/p");
        let got = diagnostics(&d);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].code.as_deref(), Some("T3-FLD-MISSING-PARTIAL"));
        let d = doc(
            "<f:render partial=\"Teaser\"/><f:render partial=\"Hero\"/><f:layout name=\"Wide\"/>",
        );
        assert!(diagnostics(&d).is_empty());
    }

    #[test]
    fn fl4_unresolvable_typoscript_roots_keep_the_tail_match() {
        let m = project();
        m.add_file("/p/packages/my_ext/Resources/Private/Solr/Hit.html", "x");
        m.add_file(
            "/p/packages/my_ext/Configuration/TypoScript/setup.typoscript",
            "plugin.tx_x.view.partialRootPaths.10 = EXT:nope/Resources/Private/Lost/\n",
        );
        assert!(diagnostics(&doc("<f:render partial=\"Hit\"/>")).is_empty());
    }

    fn doc_at(path: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            ..doc(text)
        }
    }

    #[test]
    fn dgn1_roots_added_over_a_third_party_object_are_not_checked() {
        let m = project();
        let r = "/p/packages/my_ext/Resources/Private";
        // `.200` overlays the `.0` roots fluid_styled_content sets outside the project; `page.10`
        // sets its own `.0`, so its roots are all known.
        m.add_file(
            "/p/packages/my_ext/Configuration/TypoScript/setup.typoscript",
            "lib.contentElement {\n  layoutRootPaths.200 = EXT:my_ext/Resources/Private/Fsc/Layouts/\n  partialRootPaths.200 = EXT:my_ext/Resources/Private/Fsc/Partials/\n}\n\
             page.10.templateRootPaths.0 = EXT:my_ext/Resources/Private/Page/Templates/\n\
             page.10.partialRootPaths.0 = EXT:my_ext/Resources/Private/Page/Partials/\n",
        );
        m.add_file(&format!("{r}/Fsc/Layouts/Default.html"), "x");
        m.add_file(&format!("{r}/Fsc/Partials/Header.html"), "x");
        m.add_file(&format!("{r}/Page/Templates/Home.html"), "x");
        m.add_file(&format!("{r}/Page/Partials/Main.html"), "x");
        let fsc = doc_at(
            &format!("{r}/Fsc/Layouts/Default.html"),
            "<f:render partial=\"Footer/All\"/>",
        );
        assert!(diagnostics(&fsc).is_empty(), "{:?}", diagnostics(&fsc));
        let page = doc_at(
            &format!("{r}/Page/Templates/Home.html"),
            "<f:render partial=\"main\"/><f:render partial=\"Gone\"/>",
        );
        let got = diagnostics(&page);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].message.ends_with(": Gone"));
    }

    #[test]
    fn dgn1_a_template_outside_the_standard_folders_and_typoscript_roots_is_not_checked() {
        let _m = project();
        // A mail or a third-party override: the roots are set in PHP or by a vendor constant.
        let d = doc_at(
            "/p/packages/my_ext/Resources/Private/Mail/Notice.html",
            "<f:render partial=\"Gone\"/><f:layout name=\"SystemEmail\"/>",
        );
        assert!(diagnostics(&d).is_empty(), "{:?}", diagnostics(&d));
    }

    #[test]
    fn dgn1_a_backend_module_extension_gets_the_core_backend_layouts_and_partials() {
        let m = project();
        let text = "<f:layout name=\"Module\"/><f:render partial=\"DocHeader\"/><f:render partial=\"Gone\"/>";
        let got = diagnostics(&doc(text));
        assert_eq!(got.len(), 3, "no Modules.php yet: {got:?}");
        m.add_file(
            "/p/packages/my_ext/Configuration/Backend/Modules.php",
            "<?php\nreturn [];\n",
        );
        m.bump_project_generation("/p");
        let got = diagnostics(&doc(text));
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].message.ends_with(": Gone"));
    }

    const FC: &str = "{namespace fc=Acme\\MyExt\\Components}\n";
    const TEASER: &str = "/p/packages/my_ext/Classes/Components/Molecule/Teaser/Teaser.html";
    const BUTTON: &str = "/p/packages/my_ext/Classes/Components/Button.html";

    fn components(m: &MockHost) {
        m.add_file(
            TEASER,
            "<fc:param name=\"title\" required=\"true\"/><fc:param name=\"lead\"/>\
             <fc:param name=\"url\" required/><f:argument name=\"id\" type=\"int\" optional=\"false\"/>\
             <f:argument name=\"note\" type=\"string\" optional=\"true\"/>",
        );
        m.add_file(
            BUTTON,
            "<f:argument name=\"label\" type=\"string\" optional=\"false\"/>",
        );
    }

    #[test]
    fn fl6_component_tag_goes_to_its_template_in_either_layout() {
        let m = project();
        components(&m);
        let (d, p) = at(&format!("{FC}<fc:molecule.tea|ser title=\"a\"/>"));
        assert_eq!(paths(&definition_at(&d, p)), [TEASER]);
        let (d, p) = at(&format!("{FC}<fc:but|ton/>"));
        assert_eq!(paths(&definition_at(&d, p)), [BUTTON]);
    }

    #[test]
    fn fl6_component_collection_class_directory_is_a_component_root() {
        let m = project();
        m.add_file("/p/packages/my_ext/Classes/Kit/Kit.php", "<?php\n");
        m.add_file("/p/packages/my_ext/Classes/Kit/Card.html", "x");
        let (d, p) = at("{namespace k=Acme\\MyExt\\Kit\\Kit}\n<k:ca|rd/>");
        assert_eq!(
            paths(&definition_at(&d, p)),
            ["/p/packages/my_ext/Classes/Kit/Card.html"]
        );
    }

    #[test]
    fn fl6_completion_lists_component_names_after_the_prefix() {
        let m = project();
        components(&m);
        let (d, p) = at(&format!("{FC}<fc:|"));
        let got = completion(&d, p, None);
        let l = labels(&got);
        assert!(
            l.contains(&"molecule.teaser") && l.contains(&"button"),
            "{l:?}"
        );
        let (d, p) = at(&format!("{FC}<fc:mol|"));
        assert_eq!(labels(&completion(&d, p, None)), ["molecule.teaser"]);
    }

    #[test]
    fn fl8_missing_required_component_parameters_are_warnings() {
        let m = project();
        components(&m);
        let d = doc(&format!("{FC}<fc:molecule.teaser title=\"a\" lead=\"b\"/>"));
        let got = diagnostics(&d);
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].code.as_deref(), Some("T3-FLD-MISSING-PARAM"));
        assert_eq!(got[0].severity, Severity::Warning);
        assert!(got[0].message.contains("url") && got[0].message.contains("id"));
        assert!(!got[0].message.contains("note") && !got[0].message.contains("lead"));
    }

    #[test]
    fn fl8_complete_calls_and_inline_calls_are_checked_too() {
        let m = project();
        components(&m);
        let ok = doc(&format!(
            "{FC}<fc:molecule.teaser title=\"a\" url=\"b\" id=\"1\"/><fc:button label=\"x\"/>"
        ));
        assert!(diagnostics(&ok).is_empty());
        let inline = doc(&format!("{FC}{{fc:button()}}"));
        let got = diagnostics(&inline);
        assert_eq!(got.len(), 1, "{got:?}");
        assert!(got[0].message.contains("label"));
    }

    #[test]
    fn fl8_unknown_component_is_not_reported() {
        let m = project();
        components(&m);
        assert!(diagnostics(&doc(&format!("{FC}<fc:ghost/>"))).is_empty());
    }

    /// Reads the real tree named by `T3_PROJECT_ROOT` (read-only) into the mock host and prints
    /// counts and timings only, never content.
    #[test]
    #[ignore = "reads the real project tree from T3_PROJECT_ROOT"]
    fn real_tree_viewhelper_resolution() {
        use std::collections::BTreeSet;
        use std::time::Instant;
        let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
            eprintln!("T3_PROJECT_ROOT not set, skipping");
            return;
        };
        fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
            let Ok(rd) = std::fs::read_dir(dir) else {
                return;
            };
            for e in rd.flatten() {
                let p = e.path();
                let name = e.file_name();
                let name = name.to_string_lossy();
                if p.is_dir() {
                    if !matches!(
                        name.as_ref(),
                        ".git" | "node_modules" | "vendor" | "var" | ".kiro"
                    ) {
                        walk(&p, out);
                    }
                } else {
                    out.push(p);
                }
            }
        }
        let mut files = Vec::new();
        walk(std::path::Path::new(&root), &mut files);
        let mock = MockHost::install();
        mock.set_project_root(Some(&root));
        let mut templates = Vec::new();
        for f in &files {
            let s = f.to_string_lossy().to_string();
            let name = f.file_name().unwrap().to_string_lossy().to_string();
            let private = s.contains("/Resources/Private/");
            if name == "composer.json"
                || name == "ext_localconf.php"
                || name.ends_with(".typoscript")
                || name.ends_with(".tsconfig")
            {
                if let Ok(t) = std::fs::read_to_string(f) {
                    mock.add_file(&s, &t);
                }
            } else if name.ends_with("ViewHelper.php") {
                mock.add_file(&s, "");
            } else if private && name.ends_with(".html") {
                let t = std::fs::read_to_string(f).unwrap_or_default();
                mock.add_file(&s, &t);
                templates.push((s, t));
            }
        }
        let anchor = templates.first().map(|t| t.0.clone()).unwrap_or_default();
        let project = host::project_of(&anchor).expect("project");
        let t0 = Instant::now();
        let idx = cached_index(&project).expect("index");
        let elapsed = t0.elapsed();
        let (mut usages, mut core, mut project_ns, mut resolved) = (0, 0, 0, 0);
        let mut unresolved: BTreeSet<String> = BTreeSet::new();
        let mut by_code: std::collections::BTreeMap<String, usize> = Default::default();
        for (path, text) in &templates {
            let ns = Namespaces::resolve(
                text,
                &idx.extra
                    .iter()
                    .map(|(a, b)| (a.as_str(), b.as_str()))
                    .collect::<Vec<_>>(),
            );
            let d = Document {
                path: path.clone(),
                language: "html".into(),
                version: 1,
                text: text.clone(),
            };
            for g in diagnostics(&d) {
                let code = g.code.clone().unwrap_or_default();
                *by_code.entry(code).or_insert(0) += 1;
            }
            for u in find_viewhelpers(text) {
                usages += 1;
                if is_fluid(&ns, &u.prefix) || u.prefix == "core" {
                    core += 1;
                    continue;
                }
                project_ns += 1;
                let pos = text::position(text, u.name_range.start);
                if definition_at(&d, pos).is_empty() {
                    unresolved.insert(u.prefix.clone());
                } else {
                    resolved += 1;
                }
            }
        }
        eprintln!(
            "ts_partial_roots={} ts_layout_roots={} templates={} extensions={} extra_namespaces={} vh_files={} discover_ms={:.1}",
            idx.ts_partials.len(),
            idx.ts_layouts.len(),
            templates.len(),
            idx.exts.len(),
            idx.extra.len(),
            idx.vh_files.len(),
            elapsed.as_secs_f64() * 1000.0
        );
        eprintln!(
            "usages={usages} core={core} non_core={project_ns} resolved_to_class={resolved} unresolved={}",
            project_ns - resolved
        );
        eprintln!("unresolved prefixes: {unresolved:?}");
        eprintln!("diagnostics by code: {by_code:?}");
    }
}
