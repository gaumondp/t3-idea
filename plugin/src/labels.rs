//! LB-2, LB-3, LB-5, LB-6: label navigation, completion, diagnostics, quick fix and rename.
//!
//! `shortcut:` nothing is cached. Every call reads all `composer.json` files (via
//! `ext::cached_extensions`) and every `.xlf` it needs; add a cache keyed by
//! `Project::generation` when profiles show it.

use std::collections::HashMap;
use std::ops::Range as Bytes;

use openidea_plugin::diagnostics::Document;
use openidea_plugin::host::{self, Project};
use openidea_plugin::hover::Hover;
use openidea_plugin::providers::{CodeAction, CompletionItem, CompletionKind};
use openidea_plugin::{Diagnostic, Location, Position, Range, Severity, TextEdit, TextQuery, text};
use t3idea_fluid::find_viewhelpers;
use t3idea_labels::{
    DEFAULT_LABEL_PATH, LabelIndex, TextEdit as ByteEdit, XlfFile, diff_labels, find_lll_refs,
    insert_trans_unit, parse_ext_ref, parse_lang_file_name, parse_xlf, rename_unit_id,
};
use t3idea_project::resolver::ExtensionMap;

use crate::ext::cached_extensions;

/// A label reference found in a document, with absolute byte ranges.
struct Target {
    ext_key: String,
    /// Path inside the extension; empty when only `EXT:key` was typed.
    path: String,
    key: Option<String>,
    /// `EXT:ext/path.xlf` part; `None` for a short key.
    file_range: Option<Bytes<usize>>,
    key_range: Option<Bytes<usize>>,
    /// True for a complete `LLL:EXT:` reference (checked by diagnostics).
    explicit: bool,
}

/// Project and its extensions, read once per call.
struct Ctx {
    project: Project,
    map: ExtensionMap,
}

impl Ctx {
    fn of(path: &str) -> Option<Ctx> {
        let project = host::project_of(path)?;
        let map = cached_extensions(&project).ok()?;
        Some(Ctx { project, map })
    }

    /// Key of the extension whose folder contains `path` (the longest root wins).
    fn owner(&self, path: &str) -> Option<&str> {
        self.map
            .keys()
            .into_iter()
            .filter(|k| {
                let root = self.map.root_of(k).unwrap_or_default();
                path.strip_prefix(root).is_some_and(|r| r.starts_with('/'))
            })
            .max_by_key(|k| self.map.root_of(k).map_or(0, str::len))
    }

    /// Absolute path of `path` inside extension `ext_key`.
    fn abs(&self, ext_key: &str, path: &str) -> Option<String> {
        Some(format!("{}/{path}", self.map.root_of(ext_key)?))
    }

    /// Whether the file exists, from the cached project listing (no host call).
    fn exists(&self, path: &str) -> bool {
        crate::index::contains(&self.project, path)
    }

    fn xlf(&self, path: &str) -> Option<(String, XlfFile)> {
        let text = self.project.read_file(path).ok()?;
        let file = parse_xlf(&text);
        Some((text, file))
    }
}

fn shifted(r: Bytes<usize>, by: usize) -> Bytes<usize> {
    r.start + by..r.end + by
}

fn range_of(src: &str, r: &Bytes<usize>) -> Range {
    Range::new(text::position(src, r.start), text::position(src, r.end))
}

fn contains(r: &Bytes<usize>, offset: usize) -> bool {
    r.start <= offset && offset <= r.end
}

/// Every `LLL:EXT:` reference and every literal `f:translate` key of `doc_text`.
/// `owner` is the extension a short key belongs to.
fn find_targets(doc_text: &str, owner: Option<&str>) -> Vec<Target> {
    let mut out: Vec<Target> = find_lll_refs(doc_text)
        .into_iter()
        .map(|r| Target {
            ext_key: r.ext_key,
            path: r.path,
            key: r.key,
            file_range: Some(r.file_range),
            key_range: r.key_range,
            explicit: true,
        })
        .collect();
    let extra_calls = crate::settings::label_calls();
    for vh in find_viewhelpers(doc_text) {
        if vh.name != "translate" && !extra_calls.contains(&vh.name) {
            continue;
        }
        let Some(arg) = vh.arguments.iter().find(|a| a.name == "key" && a.literal) else {
            continue;
        };
        let Some(value) = arg.value.clone() else {
            continue;
        };
        let raw = &doc_text[value.clone()];
        if raw.starts_with("LLL:") {
            continue; // already found above
        }
        if let Some(r) = parse_ext_ref(raw) {
            out.push(Target {
                ext_key: r.ext_key,
                path: r.path,
                key: r.key,
                file_range: Some(shifted(r.file_range, value.start)),
                key_range: r.key_range.map(|k| shifted(k, value.start)),
                explicit: false,
            });
        } else if let (Some(owner), false) = (
            explicit_extension(doc_text, &vh).as_deref().or(owner),
            raw.is_empty(),
        ) {
            out.push(Target {
                ext_key: owner.to_string(),
                path: DEFAULT_LABEL_PATH.to_string(),
                key: Some(raw.to_string()),
                file_range: None,
                key_range: Some(value),
                explicit: false,
            });
        }
    }
    out
}

/// The extension named by a literal `extensionName` argument of a ViewHelper call, as an extension
/// key (`OtherExt` becomes `other_ext`).
fn explicit_extension(doc_text: &str, vh: &t3idea_fluid::ViewHelperUsage) -> Option<String> {
    let arg = vh
        .arguments
        .iter()
        .find(|a| a.name == "extensionName" && a.literal)?;
    let name = doc_text[arg.value.clone()?].trim();
    if name.is_empty() {
        return None;
    }
    let mut key = String::new();
    for (i, c) in name.chars().enumerate() {
        if c.is_ascii_uppercase() {
            if i > 0 {
                key.push('_');
            }
            key.push(c.to_ascii_lowercase());
        } else {
            key.push(c);
        }
    }
    Some(key)
}

/// Location of the `<trans-unit id>` value of `key` in the file at `abs`.
fn unit_location(ctx: &Ctx, abs: &str, key: &str) -> Option<Location> {
    let (src, file) = ctx.xlf(abs)?;
    let unit = file.units.iter().find(|u| u.id == key)?;
    Some(Location {
        path: abs.to_string(),
        range: range_of(&src, &unit.id_range),
    })
}

/// LB-2: where Go to Definition on a label reference leads: the `<trans-unit id>` for a key,
/// the start of the file for the file part of a `LLL:EXT:` reference.
pub fn definition_at(doc: &Document, at: Position) -> Vec<Location> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(ctx) = Ctx::of(&doc.path) else {
        return Vec::new();
    };
    let targets = find_targets(&doc.text, ctx.owner(&doc.path));
    let Some(t) = targets.iter().find(|t| {
        [&t.key_range, &t.file_range]
            .into_iter()
            .flatten()
            .any(|r| contains(r, offset))
    }) else {
        return Vec::new();
    };
    let Some(abs) = ctx.abs(&t.ext_key, &t.path).filter(|_| !t.path.is_empty()) else {
        return Vec::new();
    };
    let on_key = t.key_range.as_ref().is_some_and(|r| contains(r, offset));
    match (&t.key, on_key) {
        (Some(key), true) => {
            let own: Vec<Location> = unit_location(&ctx, &abs, key).into_iter().collect();
            if own.is_empty() && t.path == DEFAULT_LABEL_PATH {
                // Short keys of a shared partial may live in another extension's default file.
                ctx.map
                    .keys()
                    .into_iter()
                    .filter_map(|ext| unit_location(&ctx, &ctx.abs(ext, DEFAULT_LABEL_PATH)?, key))
                    .collect()
            } else {
                own
            }
        }
        _ if ctx.exists(&abs) => vec![Location {
            path: abs,
            range: Range::default(),
        }],
        _ => Vec::new(),
    }
}

/// LB-4: hover on a label reference or `f:translate` key: every translation of the key, from the
/// default language file and its sibling `<lang>.<name>.xlf` files, as a Markdown table.
pub fn hover(doc: &Document, at: Position) -> Option<Hover> {
    let offset = text::offset(&doc.text, at)?;
    let ctx = Ctx::of(&doc.path)?;
    let targets = find_targets(&doc.text, ctx.owner(&doc.path));
    let (t, span) = targets.iter().find_map(|t| {
        [&t.key_range, &t.file_range]
            .into_iter()
            .flatten()
            .find(|r| contains(r, offset))
            .map(|r| (t, r))
    })?;
    let key = t.key.as_deref().filter(|k| !k.is_empty())?;
    let own = ctx
        .abs(&t.ext_key, &t.path)
        .filter(|_| !t.path.is_empty())?;
    let mut files = vec![own];
    if t.path == DEFAULT_LABEL_PATH && unit_location(&ctx, &files[0], key).is_none() {
        // Short keys of a shared partial may live in another extension's default file.
        files = ctx
            .map
            .keys()
            .into_iter()
            .filter_map(|ext| ctx.abs(ext, DEFAULT_LABEL_PATH))
            .collect();
    }
    let root = ctx.project.root().ok()?;
    let mut rows: Vec<(String, String)> = Vec::new();
    for abs in &files {
        let Some((dir, name)) = abs.rsplit_once('/') else {
            continue;
        };
        let text_of = |path: &str, target: bool| {
            let (_, file) = ctx.xlf(path)?;
            let unit = file.units.into_iter().find(|u| u.id == key)?;
            if target {
                unit.target
            } else {
                unit.source.or(unit.target)
            }
        };
        if let Some(text) = text_of(abs, false) {
            rows.push(("default".into(), text));
        }
        let rel = dir.strip_prefix(&format!("{root}/")).unwrap_or(dir);
        let mut siblings = crate::index::find(&ctx.project, &format!("{rel}/*.{name}"), 200);
        siblings.sort();
        for path in siblings {
            let Some(lang) = parse_lang_file_name(&path)
                .filter(|f| f.default_name == name)
                .and_then(|f| f.lang)
            else {
                continue;
            };
            if let Some(text) = text_of(&path, true) {
                rows.push((lang, text));
            }
        }
    }
    if rows.is_empty() {
        return None;
    }
    let cell = |s: &str| s.replace('|', "\\|").replace(['\r', '\n'], " ");
    let mut md = format!("**Label** `{key}`\n\n| Language | Text |\n|---|---|\n");
    for (lang, text) in rows {
        md.push_str(&format!("| {} | {} |\n", cell(&lang), cell(&text)));
    }
    Some(Hover::new(md).range(range_of(&doc.text, span)))
}

/// Completion items for `keys` of the label file `path` in `ext_key`, with the source text as detail.
fn key_items(
    ctx: &Ctx,
    ext_key: &str,
    path: &str,
    prefix: &str,
    replace: Range,
) -> Vec<CompletionItem> {
    let Some(abs) = ctx.abs(ext_key, path) else {
        return Vec::new();
    };
    let Some((_, file)) = ctx.xlf(&abs) else {
        return Vec::new();
    };
    let mut index = LabelIndex::new();
    index.add_file(ext_key, path, &file.units);
    index
        .keys_by_prefix(ext_key, path, prefix)
        .into_iter()
        .map(|(key, source)| {
            item(
                key,
                source.map(str::to_string),
                CompletionKind::Value,
                replace,
            )
        })
        .collect()
}

fn item(
    label: &str,
    detail: Option<String>,
    kind: CompletionKind,
    replace: Range,
) -> CompletionItem {
    CompletionItem {
        label: label.to_string(),
        detail,
        kind: Some(kind),
        insert_text: label.to_string(),
        snippet: false,
        replace: Some(replace),
        sort_text: None,
        filter_text: None,
        documentation: None,
        additional_edits: Vec::new(),
    }
}

/// LB-3: after `LLL:EXT:` extension keys; after `LLL:EXT:ext/` `.xlf` files of that extension;
/// after `.xlf:` and inside a literal `f:translate` key, keys with their source text.
pub fn completion(doc: &Document, at: Position) -> Vec<CompletionItem> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(ctx) = Ctx::of(&doc.path) else {
        return Vec::new();
    };
    let before = &doc.text[..offset];
    let tok_start = before
        .rfind(|c: char| !(c.is_ascii_alphanumeric() || "_.-/:".contains(c)))
        .map_or(0, |i| {
            i + before[i..].chars().next().map_or(1, char::len_utf8)
        });
    let token = &before[tok_start..];
    let replace_from = |start: usize| Range::new(text::position(&doc.text, start), at);
    if let Some(p) = token.rfind("LLL:EXT:") {
        let rest_start = tok_start + p + "LLL:EXT:".len();
        let rest = &doc.text[rest_start..offset];
        return match (rest.find('/'), rest.find(':')) {
            (None, _) => ctx
                .map
                .keys()
                .into_iter()
                .filter(|k| k.starts_with(rest))
                .map(|k| item(k, None, CompletionKind::Module, replace_from(rest_start)))
                .collect(),
            (Some(slash), None) => {
                let (ext_key, prefix) = (&rest[..slash], &rest[slash + 1..]);
                let Some(root) = ctx.map.root_of(ext_key) else {
                    return Vec::new();
                };
                // shortcut: filters every .xlf of the cached listing; fine below ~5000 files.
                let mut files: Vec<String> = crate::index::find(&ctx.project, "**/*.xlf", 5000)
                    .into_iter()
                    .filter_map(|f| f.strip_prefix(&format!("{root}/")).map(str::to_string))
                    .filter(|f| {
                        f.starts_with(prefix)
                            && parse_lang_file_name(f).is_some_and(|l| l.lang.is_none())
                    })
                    .collect();
                files.sort();
                files
                    .iter()
                    .map(|f| {
                        item(
                            f,
                            None,
                            CompletionKind::File,
                            replace_from(rest_start + slash + 1),
                        )
                    })
                    .collect()
            }
            (Some(slash), Some(colon)) if slash < colon => {
                let (ext_key, path) = (&rest[..slash], &rest[slash + 1..colon]);
                let prefix = &rest[colon + 1..];
                let from = rest_start + colon + 1;
                key_items(&ctx, ext_key, path, prefix, replace_from(from))
            }
            _ => Vec::new(),
        };
    }
    let Some(owner) = ctx.owner(&doc.path) else {
        return Vec::new();
    };
    find_targets(&doc.text, Some(owner))
        .into_iter()
        .filter(|t| t.file_range.is_none())
        .find_map(|t| {
            let r = t.key_range.filter(|r| contains(r, offset))?;
            Some(key_items(
                &ctx,
                owner,
                DEFAULT_LABEL_PATH,
                &doc.text[r.start..offset],
                replace_from(r.start),
            ))
        })
        .unwrap_or_default()
}

fn diag(range: Range, severity: Severity, code: &str, message: String) -> Diagnostic {
    let mut d = Diagnostic::new(range, severity, message);
    d.code = Some(code.to_string());
    d
}

/// LB-5: `LLL:EXT:` references to a missing file or key are errors. In a translation file
/// (`<lang>.locallang.xlf`) keys missing from it or left over versus the default file in the SAME
/// folder are warnings; without that default file nothing is reported. References to unknown
/// extensions (for instance core ones) are never reported.
pub fn diagnostics(doc: &Document) -> Vec<Diagnostic> {
    let Some(ctx) = Ctx::of(&doc.path) else {
        return Vec::new();
    };
    let mut out = reference_diagnostics(&ctx, doc);
    out.extend(translation_diagnostics(&ctx, doc));
    out
}

/// Whether the key ending at byte `end` goes on with a Fluid variable (`columns.{col}`): the
/// real key is only known at render time.
fn is_dynamic(text: &str, end: usize) -> bool {
    let rest = text.get(end..).unwrap_or_default();
    rest.starts_with('{') || rest.starts_with(".{")
}

fn reference_diagnostics(ctx: &Ctx, doc: &Document) -> Vec<Diagnostic> {
    let mut files: HashMap<String, Option<XlfFile>> = HashMap::new();
    let mut out = Vec::new();
    for t in find_targets(&doc.text, None)
        .into_iter()
        .filter(|t| t.explicit)
    {
        let (Some(abs), Some(file_range)) = (ctx.abs(&t.ext_key, &t.path), &t.file_range) else {
            continue;
        };
        if t.path.is_empty() {
            continue;
        }
        let file = files
            .entry(abs.clone())
            .or_insert_with(|| ctx.xlf(&abs).map(|(_, f)| f));
        let Some(file) = file else {
            if !ctx.exists(&abs) {
                out.push(diag(
                    range_of(&doc.text, file_range),
                    Severity::Error,
                    "T3-LBL-MISSING-FILE",
                    format!("Label file not found: {}", t.path),
                ));
            }
            continue;
        };
        if let (Some(key), Some(kr)) = (&t.key, &t.key_range)
            && !key.is_empty()
            && !is_dynamic(&doc.text, kr.end)
            && !file.units.iter().any(|u| &u.id == key)
        {
            out.push(diag(
                range_of(&doc.text, kr),
                Severity::Error,
                "T3-LBL-MISSING-KEY",
                format!("Label '{key}' not found in {}", t.path),
            ));
        }
    }
    out
}

fn translation_diagnostics(ctx: &Ctx, doc: &Document) -> Vec<Diagnostic> {
    let Some(lang) = parse_lang_file_name(&doc.path).filter(|l| l.lang.is_some()) else {
        return Vec::new();
    };
    let Some((dir, _)) = doc.path.rsplit_once('/') else {
        return Vec::new();
    };
    let Some((_, default)) = ctx.xlf(&format!("{dir}/{}", lang.default_name)) else {
        return Vec::new();
    };
    let translation = parse_xlf(&doc.text);
    let diff = diff_labels(&default, &translation);
    let mut out = Vec::new();
    // shortcut: an `Overrides/` folder is taken as `locallangXMLOverride` files, which override
    // only some keys; read the registrations in ext_localconf.php if other folders hold them.
    let partial_override = doc.path.contains("/Overrides/");
    if let Some(at) = diff.missing_range.filter(|_| !partial_override) {
        // One finding for the file: the keys all sit on the `<file>` tag.
        let message = match diff.missing.as_slice() {
            [] => None,
            [one] => Some(format!("Label '{}' is not translated", one.key)),
            many => {
                let shown: Vec<&str> = many.iter().take(5).map(|m| m.key.as_str()).collect();
                let more = if many.len() > 5 { ", …" } else { "" };
                Some(format!(
                    "{} labels are not translated: {}{more}",
                    many.len(),
                    shown.join(", ")
                ))
            }
        };
        if let Some(message) = message {
            out.push(diag(
                range_of(&doc.text, &at),
                Severity::Warning,
                "T3-LBL-UNTRANSLATED",
                message,
            ));
        }
    }
    for (key, id_range) in diff.leftover {
        out.push(diag(
            range_of(&doc.text, &id_range),
            Severity::Warning,
            "T3-LBL-LEFTOVER",
            format!("Label '{key}' does not exist in the default file"),
        ));
    }
    out
}

fn edit(src: &str, e: ByteEdit) -> TextEdit {
    TextEdit {
        range: range_of(src, &e.range),
        text: e.new_text,
    }
}

/// LB-5 quick fix: "Create label" for the missing-key diagnostic whose range is `range`;
/// inserts a `<trans-unit>` (source text = the key) into the referenced file.
pub fn quick_fix_create_label(doc: &Document, range: Range) -> Option<CodeAction> {
    let ctx = Ctx::of(&doc.path)?;
    let t = find_targets(&doc.text, None).into_iter().find(|t| {
        t.explicit && t.key_range.as_ref().map(|r| range_of(&doc.text, r)) == Some(range)
    })?;
    let key = t.key.filter(|k| !k.is_empty())?;
    let abs = ctx.abs(&t.ext_key, &t.path)?;
    let (src, file) = ctx.xlf(&abs)?;
    if file.units.iter().any(|u| u.id == key) {
        return None;
    }
    let e = insert_trans_unit(&src, &file, &key, &key)?;
    Some(CodeAction {
        title: "Create label".to_string(),
        kind: Some("quickfix".to_string()),
        preferred: true,
        edits: vec![(abs, vec![edit(&src, e)])],
        data: None,
    })
}

/// The label under the cursor: a reference, or the `id` of a `<trans-unit>` of an `.xlf` document.
/// Returns extension key, path inside the extension and key.
// shortcut: the plugin API has no rename provider (API 1.19); wire through documentIndexers anchors (indexing guide) later.
#[allow(dead_code)]
fn label_at(ctx: &Ctx, doc: &Document, offset: usize) -> Option<(String, String, String)> {
    let owner = ctx.owner(&doc.path);
    if parse_lang_file_name(&doc.path).is_some() {
        let owner = owner?;
        let unit = parse_xlf(&doc.text)
            .units
            .into_iter()
            .find(|u| contains(&u.id_range, offset))?;
        let rel = doc
            .path
            .strip_prefix(ctx.map.root_of(owner)?)?
            .trim_start_matches('/');
        return Some((owner.to_string(), rel.to_string(), unit.id));
    }
    find_targets(&doc.text, owner).into_iter().find_map(|t| {
        let key = t.key.filter(|k| !k.is_empty())?;
        contains(t.key_range.as_ref()?, offset).then_some((t.ext_key, t.path, key))
    })
}

/// LB-6: renames label `key` (under the cursor in a reference or on a `<trans-unit id>`) to
/// `new_name` in the default file, in every translation next to it and in every `LLL:EXT:`
/// reference or `f:translate` key of the project. Each edit covers exactly the key. Empty when the
/// cursor is not on a label, the name is invalid or already used in the default file.
/// `shortcut:` usages come from a text search for the key (capped at 10 000 matches); a key
/// that is also a common word costs one file read per matching file.
// shortcut: the plugin API has no rename provider (API 1.19); wire through documentIndexers anchors (indexing guide) later.
#[allow(dead_code)]
pub fn rename_edits(doc: &Document, at: Position, new_name: &str) -> Vec<(String, Vec<TextEdit>)> {
    let Some(offset) = text::offset(&doc.text, at) else {
        return Vec::new();
    };
    let Some(ctx) = Ctx::of(&doc.path) else {
        return Vec::new();
    };
    let Some((ext_key, path, key)) = label_at(&ctx, doc, offset) else {
        return Vec::new();
    };
    let Some(abs) = ctx.abs(&ext_key, &path) else {
        return Vec::new();
    };
    let Some(lang) = parse_lang_file_name(&abs) else {
        return Vec::new();
    };
    let Some((dir, _)) = abs.rsplit_once('/') else {
        return Vec::new();
    };
    let default_abs = format!("{dir}/{}", lang.default_name);
    let mut out: Vec<(String, Vec<TextEdit>)> = Vec::new();
    // The default file first: it decides whether the new name is acceptable.
    let Some((src, file)) = ctx.xlf(&default_abs) else {
        return Vec::new();
    };
    let Some(e) = rename_unit_id(&file, &key, new_name) else {
        return Vec::new();
    };
    out.push((default_abs.clone(), vec![edit(&src, e)]));
    for f in crate::index::find(&ctx.project, "**/*.xlf", 5000) {
        let same_folder = f.rsplit_once('/').is_some_and(|(d, _)| d == dir);
        let sibling = parse_lang_file_name(&f)
            .is_some_and(|l| l.lang.is_some() && l.default_name == lang.default_name);
        if !(same_folder && sibling) {
            continue;
        }
        if let Some((src, file)) = ctx.xlf(&f)
            && let Some(e) = rename_unit_id(&file, &key, new_name)
        {
            out.push((f, vec![edit(&src, e)]));
        }
    }
    let query = TextQuery {
        pattern: key.clone(),
        case_sensitive: true,
        ..TextQuery::default()
    };
    let mut paths: Vec<String> = ctx
        .project
        .search_text(&query, 10_000)
        .map(|s| s.matches.into_iter().map(|m| m.location.path).collect())
        .unwrap_or_default();
    paths.sort();
    paths.dedup();
    for p in paths {
        if parse_lang_file_name(&p).is_some() {
            continue;
        }
        let Ok(src) = ctx.project.read_file(&p) else {
            continue;
        };
        let edits: Vec<TextEdit> = find_targets(&src, ctx.owner(&p))
            .into_iter()
            .filter(|t| t.ext_key == ext_key && t.path == path && t.key.as_deref() == Some(&key))
            .filter_map(|t| {
                Some(TextEdit {
                    range: range_of(&src, &t.key_range?),
                    text: new_name.to_string(),
                })
            })
            .collect();
        if !edits.is_empty() {
            out.push((p, edits));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;
    use openidea_plugin::{Severity, TextMatch, TextSearch, text};

    const COMPOSER: &str = r#"{"name":"v/my-ext","type":"typo3-cms-extension","extra":{"typo3/cms":{"extension-key":"my_ext"}}}"#;
    const LANG: &str = "/p/packages/my_ext/Resources/Private/Language";
    const DEFAULT: &str = "<?xml version=\"1.0\"?>\n<xliff version=\"1.2\">\n  <file source-language=\"en\" original=\"x\">\n    <body>\n      <trans-unit id=\"title\">\n        <source>Hello</source>\n      </trans-unit>\n      <trans-unit id=\"intro\">\n        <source>Intro text</source>\n      </trans-unit>\n    </body>\n  </file>\n</xliff>\n";
    const DE: &str = "<?xml version=\"1.0\"?>\n<xliff version=\"1.2\">\n  <file source-language=\"en\" target-language=\"de\" original=\"x\">\n    <body>\n      <trans-unit id=\"title\">\n        <source>Hello</source>\n        <target>Hallo</target>\n      </trans-unit>\n      <trans-unit id=\"old\">\n        <source>Old</source>\n        <target>Alt</target>\n      </trans-unit>\n    </body>\n  </file>\n</xliff>\n";

    fn setup() -> MockHost {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/my_ext/composer.json", COMPOSER);
        mock.add_file(&format!("{LANG}/locallang.xlf"), DEFAULT);
        mock
    }

    fn doc(path: &str, text: &str) -> Document {
        Document {
            path: path.into(),
            language: "html".into(),
            version: 1,
            text: text.into(),
        }
    }

    fn tpl(text: &str) -> Document {
        doc(
            "/p/packages/my_ext/Resources/Private/Templates/A.html",
            text,
        )
    }

    /// Cursor `n` bytes after the first occurrence of `needle`.
    fn at(text: &str, needle: &str, n: usize) -> Position {
        text::position(text, text.find(needle).unwrap() + n)
    }

    fn id_pos(xlf: &str, id: &str) -> Position {
        text::position(xlf, xlf.find(&format!("id=\"{id}\"")).unwrap() + 4)
    }

    const REF: &str = "LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:intro";

    fn lb4_setup() -> MockHost {
        let m = setup();
        m.add_file(&format!("{LANG}/de.locallang.xlf"), DE);
        m.add_file(
            &format!("{LANG}/fr.locallang.xlf"),
            &DE.replace("Hallo", "Salut | a\nb")
                .replace("\"de\"", "\"fr\""),
        );
        m.add_file(
            &format!("{LANG}/de.other.xlf"),
            &DE.replace("Hallo", "Other"),
        );
        m
    }

    #[test]
    fn lb4_hover_lists_every_translation_of_an_lll_key() {
        let _m = lb4_setup();
        let d = doc(
            "/p/a.typoscript",
            &format!("label = {}\n", REF.replace("intro", "title")),
        );
        let h = hover(&d, at(&d.text, ":title", 3)).expect("hover");
        let md = &h.markdown;
        let default = md.find("| default | Hello |").expect(md);
        let de = md.find("| de | Hallo |").expect(md);
        let fr = md.find("| fr | Salut \\| a b |").expect(md);
        assert!(default < de && de < fr, "{md}");
        assert!(!md.contains("Other"), "{md}");
        assert_eq!(h.range.map(|r| r.start.line), Some(0));
    }

    #[test]
    fn lb4_hover_skips_languages_without_the_key_and_works_on_the_file_part() {
        let _m = lb4_setup();
        let d = doc("/p/a.typoscript", &format!("label = {REF}\n"));
        let h = hover(&d, at(&d.text, "locallang.xlf", 2)).expect("hover");
        assert!(
            h.markdown.contains("| default | Intro text |"),
            "{}",
            h.markdown
        );
        assert!(!h.markdown.contains("| de |"), "{}", h.markdown);
    }

    #[test]
    fn lb4_hover_on_an_f_translate_short_key() {
        let _m = lb4_setup();
        let d = tpl("<f:translate key=\"title\"/>");
        let h = hover(&d, at(&d.text, "title", 2)).expect("hover");
        assert!(h.markdown.contains("| de | Hallo |"), "{}", h.markdown);
    }

    #[test]
    fn lb4_no_hover_for_unknown_keys_or_other_text() {
        let _m = lb4_setup();
        let d = doc(
            "/p/a.typoscript",
            "label = LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:nope\nx = y\n",
        );
        assert!(hover(&d, at(&d.text, ":nope", 3)).is_none());
        assert!(hover(&d, at(&d.text, "x = y", 1)).is_none());
    }

    #[test]
    fn lb2_lll_key_goes_to_the_trans_unit_id() {
        let _m = setup();
        let d = doc("/p/a.typoscript", &format!("label = {REF}\n"));
        let got = definition_at(&d, at(&d.text, ":intro", 3));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, format!("{LANG}/locallang.xlf"));
        assert_eq!(got[0].range.start, id_pos(DEFAULT, "intro"));
        let end = text::position(DEFAULT, DEFAULT.find("intro\"").unwrap() + 5);
        assert_eq!(got[0].range.end, end);
    }

    #[test]
    fn lb2_lll_file_part_goes_to_the_file_start() {
        let _m = setup();
        let d = doc("/p/a.typoscript", &format!("label = {REF}\n"));
        let got = definition_at(&d, at(&d.text, "Resources", 2));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].path, format!("{LANG}/locallang.xlf"));
        assert_eq!(got[0].range, Range::default());
    }

    #[test]
    fn lb2_unknown_key_or_unrelated_text_gives_nothing() {
        let _m = setup();
        let d = doc("/p/a.typoscript", &format!("label = {REF}x\nother\n"));
        assert!(definition_at(&d, at(&d.text, ":introx", 3)).is_empty());
        assert!(definition_at(&d, Position::new(1, 1)).is_empty());
    }

    #[test]
    fn lb2_short_key_in_a_tag_resolves_in_the_owning_extension() {
        let _m = setup();
        let d = tpl("<f:translate key=\"title\" />\n");
        let got = definition_at(&d, at(&d.text, "title", 2));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, format!("{LANG}/locallang.xlf"));
        assert_eq!(got[0].range.start, id_pos(DEFAULT, "title"));
    }

    #[test]
    fn fn4_extra_label_calls_from_settings_are_label_keys_too() {
        let m = setup();
        let d = tpl("<my:label key=\"title\" />\n");
        assert!(definition_at(&d, at(&d.text, "title", 2)).is_empty());
        m.set_setting("labelCalls", r#"["my:label"]"#);
        let got = definition_at(&d, at(&d.text, "title", 2));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].range.start, id_pos(DEFAULT, "title"));
    }

    #[test]
    fn lb2_short_key_missing_in_the_owner_falls_back_to_other_extensions() {
        let mock = setup();
        mock.add_file(
            "/p/packages/other/composer.json",
            &COMPOSER.replace("my_ext", "other"),
        );
        let other = "/p/packages/other/Resources/Private/Language/locallang.xlf";
        mock.add_file(other, &DEFAULT.replace("title", "shared.key"));
        let d = tpl("<f:translate key=\"shared.key\" />\n");
        let got = definition_at(&d, at(&d.text, "shared.key", 2));
        assert_eq!(got.len(), 1, "{got:?}");
        assert_eq!(got[0].path, other);
        let d = tpl("<f:translate key=\"nowhere.key\" />\n");
        assert!(definition_at(&d, at(&d.text, "nowhere.key", 2)).is_empty());
    }

    #[test]
    fn lb2_extension_name_argument_selects_the_extension_of_the_label() {
        let mock = setup();
        mock.add_file(
            "/p/packages/other_ext/composer.json",
            &COMPOSER.replace("my_ext", "other_ext"),
        );
        let other = "/p/packages/other_ext/Resources/Private/Language/locallang.xlf";
        mock.add_file(other, DEFAULT); // same key `title` as my_ext
        for call in [
            "{f:translate(extensionName: 'other_ext', key: 'title')}\n",
            "<f:translate key=\"title\" extensionName=\"OtherExt\" />\n",
        ] {
            let d = tpl(call);
            let got = definition_at(&d, at(&d.text, "title", 2));
            assert_eq!(got.len(), 1, "{call}: {got:?}");
            assert_eq!(got[0].path, other, "{call}");
        }
    }

    #[test]
    fn lb2_short_key_in_inline_form_and_full_reference_in_translate() {
        let _m = setup();
        let d = tpl("{f:translate(key: 'intro')}\n");
        let got = definition_at(&d, at(&d.text, "intro", 1));
        assert_eq!(got[0].range.start, id_pos(DEFAULT, "intro"));
        let d = tpl(&format!("<f:translate key=\"{REF}\" />\n"));
        let got = definition_at(&d, at(&d.text, ":intro", 2));
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].range.start, id_pos(DEFAULT, "intro"));
    }

    #[test]
    fn lb2_short_key_outside_any_extension_gives_nothing() {
        let _m = setup();
        let d = doc("/p/other/A.html", "<f:translate key=\"title\" />\n");
        assert!(definition_at(&d, at(&d.text, "title", 2)).is_empty());
    }

    fn labels(items: &[CompletionItem]) -> Vec<&str> {
        items.iter().map(|i| i.label.as_str()).collect()
    }

    #[test]
    fn lb3_extension_keys_after_lll_ext() {
        let _m = setup();
        let d = doc("/p/a.typoscript", "x = LLL:EXT:my\n");
        let got = completion(&d, at(&d.text, "my", 2));
        assert_eq!(labels(&got), ["my_ext"]);
        let none = completion(&d, at(&d.text, "my", 0));
        assert!(none.is_empty() || labels(&none) == ["my_ext"]);
        let d = doc("/p/a.typoscript", "x = LLL:EXT:zz\n");
        assert!(completion(&d, at(&d.text, "zz", 2)).is_empty());
    }

    #[test]
    fn lb3_xlf_files_after_the_extension_key() {
        let m = setup();
        m.add_file(&format!("{LANG}/de.locallang.xlf"), DE);
        m.add_file(&format!("{LANG}/locallang_db.xlf"), DEFAULT);
        m.add_file("/p/packages/my_ext/Classes/A.php", "<?php");
        let d = doc("/p/a.typoscript", "x = LLL:EXT:my_ext/Res\n");
        let got = completion(&d, at(&d.text, "Res", 3));
        let l = labels(&got);
        assert!(
            l.contains(&"Resources/Private/Language/locallang.xlf"),
            "{l:?}"
        );
        assert!(l.contains(&"Resources/Private/Language/locallang_db.xlf"));
        assert!(!l.iter().any(|x| x.ends_with("php")));
        assert!(!l.iter().any(|x| x.contains("de.locallang")), "{l:?}");
    }

    #[test]
    fn lb3_keys_with_source_text_after_the_file() {
        let _m = setup();
        let d = doc("/p/a.typoscript", &format!("x = {REF}\n"));
        let got = completion(&d, at(&d.text, ":intro", 3));
        assert_eq!(labels(&got), ["intro"]);
        assert_eq!(got[0].detail.as_deref(), Some("Intro text"));
        assert_eq!(got[0].insert_text, "intro");
        let d = doc(
            "/p/a.typoscript",
            "x = LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:\n",
        );
        let got = completion(&d, Position::new(0, d.text.trim_end().len() as u32));
        assert_eq!(labels(&got), ["intro", "title"]);
    }

    #[test]
    fn lb3_keys_inside_f_translate() {
        let _m = setup();
        let d = tpl("<f:translate key=\"ti\" />\n");
        let got = completion(&d, at(&d.text, "ti", 2));
        assert_eq!(labels(&got), ["title"]);
        assert_eq!(got[0].detail.as_deref(), Some("Hello"));
        let d = tpl("{f:translate(key: 'in')}\n");
        let got = completion(&d, at(&d.text, "in", 2));
        assert_eq!(labels(&got), ["intro"]);
        let d = tpl("<f:link key=\"ti\" />\n");
        assert!(completion(&d, at(&d.text, "ti", 2)).is_empty());
    }

    #[test]
    fn lb5_a_key_built_from_a_variable_is_not_reported() {
        let _m = setup();
        let d = tpl(
            "<f:translate key=\"LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:columns.{col}\"/>\n{f:translate(key: 'LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:x{n}')}\n",
        );
        let got = diagnostics(&d);
        assert!(got.is_empty(), "{got:?}");
    }

    #[test]
    fn lb5_missing_file_and_key_are_errors() {
        let _m = setup();
        let d = doc(
            "/p/a.typoscript",
            "a = LLL:EXT:my_ext/Resources/Private/Language/nope.xlf:k\nb = LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:nokey\nc = LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:title\nd = LLL:EXT:core/Resources/Private/Language/x.xlf:k\n",
        );
        let got = diagnostics(&d);
        assert_eq!(got.len(), 2, "{got:?}");
        assert_eq!(got[0].code.as_deref(), Some("T3-LBL-MISSING-FILE"));
        assert_eq!(got[0].severity, Severity::Error);
        assert_eq!(got[0].range.start, Position::new(0, 8));
        assert_eq!(got[1].code.as_deref(), Some("T3-LBL-MISSING-KEY"));
        assert_eq!(got[1].severity, Severity::Error);
        assert_eq!(got[1].range.start.line, 1);
        let line = d.text.lines().nth(1).unwrap();
        assert_eq!(got[1].range.end.character as usize, line.len());
        assert_eq!(
            got[1].range.end.character - got[1].range.start.character,
            "nokey".len() as u32
        );
    }

    #[test]
    fn lb5_translation_warnings_against_the_default_file_in_the_same_folder() {
        let m = setup();
        let path = format!("{LANG}/de.locallang.xlf");
        m.add_file(&path, DE);
        let d = doc(&path, DE);
        let got = diagnostics(&d);
        let codes: Vec<_> = got.iter().filter_map(|x| x.code.as_deref()).collect();
        assert_eq!(codes, ["T3-LBL-UNTRANSLATED", "T3-LBL-LEFTOVER"], "{got:?}");
        assert!(got.iter().all(|x| x.severity == Severity::Warning));
        assert!(got[0].message.contains("intro"));
        assert_eq!(got[1].range.start, id_pos(DE, "old"));
    }

    #[test]
    fn lb5_untranslated_labels_are_one_finding_per_file() {
        let m = setup();
        let many: String = (0..8)
            .map(|i| format!("      <trans-unit id=\"k{i}\">\n        <source>S</source>\n      </trans-unit>\n"))
            .collect();
        m.add_file(
            &format!("{LANG}/locallang.xlf"),
            &DEFAULT.replace("    <body>\n", &format!("    <body>\n{many}")),
        );
        let path = format!("{LANG}/de.locallang.xlf");
        let got = diagnostics(&doc(&path, DE));
        let un: Vec<_> = got
            .iter()
            .filter(|x| x.code.as_deref() == Some("T3-LBL-UNTRANSLATED"))
            .collect();
        assert_eq!(un.len(), 1, "{got:?}");
        assert!(
            un[0]
                .message
                .starts_with("9 labels are not translated: k0, k1, k2, k3, k4, …"),
            "{}",
            un[0].message
        );
    }

    #[test]
    fn lb5_an_override_file_translates_only_what_it_overrides() {
        let m = setup();
        // locallangXMLOverride files: a key they leave out keeps the original translation.
        let dir = "/p/packages/my_ext/Resources/Private/Language/Overrides/Solr";
        m.add_file(&format!("{dir}/locallang.xlf"), DEFAULT);
        let path = format!("{dir}/de.locallang.xlf");
        let codes: Vec<_> = diagnostics(&doc(&path, DE))
            .into_iter()
            .filter_map(|x| x.code)
            .collect();
        assert_eq!(codes, ["T3-LBL-LEFTOVER"]);
    }

    #[test]
    fn lb5_translation_without_a_default_file_next_to_it_gives_nothing() {
        let m = setup();
        let path = "/p/site/l10n/de.locallang.xlf";
        m.add_file(path, DE);
        assert!(diagnostics(&doc(path, DE)).is_empty());
    }

    #[test]
    fn lb5_quick_fix_creates_the_trans_unit() {
        let _m = setup();
        let d = doc(
            "/p/a.typoscript",
            "b = LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:new.key\n",
        );
        let diag = &diagnostics(&d)[0];
        assert_eq!(diag.code.as_deref(), Some("T3-LBL-MISSING-KEY"));
        let fix = quick_fix_create_label(&d, diag.range).expect("action");
        assert_eq!(fix.title, "Create label");
        assert_eq!(fix.edits.len(), 1);
        assert_eq!(fix.edits[0].0, format!("{LANG}/locallang.xlf"));
        let e = &fix.edits[0].1[0];
        assert!(e.text.contains("<trans-unit id=\"new.key\">"), "{}", e.text);
        let r = e.range;
        let off = text::offset(DEFAULT, r.start).unwrap();
        assert!(DEFAULT[off..].starts_with("    </body>") || DEFAULT[off..].starts_with("</body>"));
        let other = Range::new(Position::new(0, 0), Position::new(0, 1));
        assert!(quick_fix_create_label(&d, other).is_none());
    }

    #[test]
    fn lb6_rename_in_every_language_file_and_every_reference() {
        let m = setup();
        m.add_file(&format!("{LANG}/de.locallang.xlf"), DE);
        let ts = format!(
            "a = {REF}\nb = LLL:EXT:my_ext/Resources/Private/Language/locallang.xlf:introx\n"
        );
        let html = "<f:translate key=\"intro\" /> {f:translate(key: 'intro')} <f:translate key=\"title\" />\n";
        m.add_file("/p/a.typoscript", &ts);
        m.add_file(
            "/p/packages/my_ext/Resources/Private/Templates/A.html",
            html,
        );
        m.on_search(|_, _| {
            let hit = |p: &str| TextMatch {
                location: Location {
                    path: p.into(),
                    range: Range::default(),
                },
                line: String::new(),
            };
            Ok(TextSearch {
                limit_hit: false,
                matches: vec![
                    hit("/p/a.typoscript"),
                    hit("/p/a.typoscript"),
                    hit("/p/packages/my_ext/Resources/Private/Templates/A.html"),
                ],
            })
        });
        let d = doc("/p/a.typoscript", &ts);
        let got = rename_edits(&d, at(&ts, ":intro", 3), "lead");
        let files: Vec<_> = got.iter().map(|(p, _)| p.as_str()).collect();
        assert!(
            files.contains(&format!("{LANG}/locallang.xlf").as_str()),
            "{files:?}"
        );
        assert_eq!(
            got.iter().filter(|(p, _)| p == "/p/a.typoscript").count(),
            1
        );
        let apply = |path: &str, original: &str| {
            let mut edits: Vec<_> = got
                .iter()
                .filter(|(p, _)| p == path)
                .flat_map(|(_, e)| e.clone())
                .map(|e| {
                    (
                        text::offset(original, e.range.start).unwrap(),
                        text::offset(original, e.range.end).unwrap(),
                        e.text,
                    )
                })
                .collect();
            edits.sort();
            let mut out = original.to_string();
            for (s, e, t) in edits.into_iter().rev() {
                out.replace_range(s..e, &t);
            }
            out
        };
        let ts2 = apply("/p/a.typoscript", &ts);
        assert!(ts2.contains("locallang.xlf:lead\n"), "{ts2}");
        assert!(ts2.contains(":introx"), "unrelated key kept: {ts2}");
        let html2 = apply(
            "/p/packages/my_ext/Resources/Private/Templates/A.html",
            html,
        );
        assert_eq!(
            html2,
            "<f:translate key=\"lead\" /> {f:translate(key: 'lead')} <f:translate key=\"title\" />\n"
        );
        let def2 = apply(&format!("{LANG}/locallang.xlf"), DEFAULT);
        assert!(def2.contains("id=\"lead\"") && !def2.contains("id=\"intro\""));
        assert_eq!(
            apply(&format!("{LANG}/de.locallang.xlf"), DE),
            DE,
            "de has no intro unit"
        );
    }

    #[test]
    fn lb6_rename_from_the_trans_unit_and_translation_files_follow() {
        let m = setup();
        let de = &DE.replace("id=\"old\"", "id=\"intro\"");
        m.add_file(&format!("{LANG}/de.locallang.xlf"), de);
        let d = doc(&format!("{LANG}/locallang.xlf"), DEFAULT);
        let got = rename_edits(&d, id_pos(DEFAULT, "intro"), "lead");
        let files: Vec<_> = got.iter().map(|(p, _)| p.clone()).collect();
        assert!(
            files.contains(&format!("{LANG}/locallang.xlf")),
            "{files:?}"
        );
        assert!(files.contains(&format!("{LANG}/de.locallang.xlf")));
        for (_, edits) in &got {
            assert!(edits.iter().all(|e| e.text == "lead"));
        }
    }

    #[test]
    fn lb6_rename_refuses_an_existing_or_invalid_name() {
        let _m = setup();
        let d = doc(&format!("{LANG}/locallang.xlf"), DEFAULT);
        assert!(rename_edits(&d, id_pos(DEFAULT, "intro"), "title").is_empty());
        assert!(rename_edits(&d, id_pos(DEFAULT, "intro"), "bad key").is_empty());
    }
}
