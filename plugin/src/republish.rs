//! Diagnostics for files the provider answered before the project was indexed.
//!
//! The host asks the diagnostics provider when a document opens and after each edit, never
//! again on its own. An answer given while an index was missing (after a start, a reload or an
//! idle reclaim) lacks the index-based problems until the next edit. Such files are noted; once
//! the project is indexed their problems are published (`host::publish_diagnostics`). The next
//! provider answer for the file clears the published copy, so the two never show twice.
//!
//! Published problems outlive the instance, so the published paths are kept in the plugin's
//! private directory and cleared by the next instance's `activate`.
// shortcut: a file closed before its next provider answer keeps its published copy until the
// next instance starts; clear on `file-closed` if that copy goes stale in practice.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};

use openidea_plugin::diagnostics::Document;
use openidea_plugin::host::{self, Project};
use openidea_plugin::{Diagnostic, LogLevel};

/// File in the plugin directory listing the published paths, one per line.
const FILE: &str = "published-diagnostics.txt";

thread_local! {
    /// Files answered with an index missing: path to editor language.
    static COLD: RefCell<BTreeMap<String, String>> = const { RefCell::new(BTreeMap::new()) };
    /// Files whose problems this plugin published; `None` until read from [`FILE`].
    static PUBLISHED: RefCell<Option<BTreeSet<String>>> = const { RefCell::new(None) };
}

/// After a provider answer for `doc`: notes it when `missed` (an index was missing) or when the
/// call waited behind an indexing (the host dropped that late answer), else clears a published
/// copy, since the provider's answer now holds every problem.
pub fn after_answer(doc: &Document, missed: bool) {
    if missed || crate::index::queued_behind_indexing() {
        COLD.with(|c| {
            c.borrow_mut()
                .insert(doc.path.clone(), doc.language.clone())
        });
        return;
    }
    COLD.with(|c| c.borrow_mut().remove(&doc.path));
    if with_published(|p| p.remove(&doc.path)) {
        publish(&doc.path, &[]);
    }
}

/// Once `project` is indexed: publishes the problems of its files answered too early, computed
/// by `diagnostics` from their current text (unsaved edits win).
pub fn after_index(project: &Project, diagnostics: impl Fn(&Document) -> Vec<Diagnostic>) {
    let Ok(root) = project.root() else {
        return;
    };
    let prefix = format!("{}/", root.trim_end_matches('/'));
    let cold: Vec<(String, String)> = COLD.with(|c| {
        let mut c = c.borrow_mut();
        let mine: Vec<String> = c
            .keys()
            .filter(|p| p.starts_with(&prefix))
            .cloned()
            .collect();
        mine.into_iter()
            .filter_map(|p| c.remove_entry(&p))
            .collect()
    });
    for (path, language) in cold {
        let Ok(text) = project.read_file(&path) else {
            continue;
        };
        let doc = Document {
            path: path.clone(),
            language,
            version: 0,
            text,
        };
        let found = diagnostics(&doc);
        if found.is_empty() {
            continue;
        }
        with_published(|p| p.insert(path.clone()));
        publish(&path, &found);
    }
}

/// Notes a file opened while its project was being indexed: the host asked for its problems
/// about 300 ms after the open, and that request waited behind the indexing.
pub fn note_opened(path: &str) {
    if let Some(language) = language_of(path) {
        COLD.with(|c| {
            c.borrow_mut()
                .insert(path.to_string(), language.to_string())
        });
    }
}

/// Editor language of `path` among the ones the diagnostics provider is declared for.
fn language_of(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next()?;
    if matches!(name, "setup.txt" | "constants.txt") {
        return Some("typoscript");
    }
    Some(match name.rsplit_once('.')?.1 {
        "typoscript" => "typoscript",
        "tsconfig" => "tsconfig",
        "xlf" | "xml" => "xml",
        "html" => "html",
        "php" => "php",
        "yaml" | "yml" => "yaml",
        _ => return None,
    })
}

/// Forgets the noted files of `project`: it has nothing to index.
pub fn forget(project: &Project) {
    if let Ok(root) = project.root() {
        let prefix = format!("{}/", root.trim_end_matches('/'));
        COLD.with(|c| c.borrow_mut().retain(|p, _| !p.starts_with(&prefix)));
    }
}

/// Clears every problem an earlier instance published (called from `activate`).
pub fn clear_all() {
    let paths: Vec<String> = with_published(|p| std::mem::take(p).into_iter().collect());
    for path in paths {
        publish(&path, &[]);
    }
}

/// Runs `f` on the published set, loaded from [`FILE`] on first use, and saves it when `f`
/// changed it. Returns what `f` returns.
fn with_published<T>(f: impl FnOnce(&mut BTreeSet<String>) -> T) -> T {
    PUBLISHED.with(|p| {
        let mut p = p.borrow_mut();
        let set = p.get_or_insert_with(|| {
            file()
                .and_then(|f| host::fs::read_file(&f).ok())
                .map(|t| t.lines().map(str::to_string).collect())
                .unwrap_or_default()
        });
        // Callers only insert, remove or empty: a real change always changes the size.
        let before = set.len();
        let out = f(set);
        if set.len() != before
            && let Some(f) = file()
        {
            let text: Vec<&str> = set.iter().map(String::as_str).collect();
            let _ = host::fs::write_file(&f, &text.join("\n"));
        }
        out
    })
}

fn file() -> Option<String> {
    host::fs::plugin_dir().ok().map(|d| format!("{d}/{FILE}"))
}

fn publish(path: &str, items: &[Diagnostic]) {
    if let Err(e) = host::publish_diagnostics(path, items) {
        host::log(
            LogLevel::Warn,
            &format!("publishing problems of {path}: {e:?}"),
        );
        crate::debug::note("publishing problems", &format!("{path}: {e:?}"));
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    #[test]
    fn dbg6_a_refused_publication_is_noted() {
        let mock = MockHost::install().with_capabilities(&["events"]);
        mock.set_setting("debug.enabled", "true");
        publish("/p/a.typoscript", &[]);
        let o = mock.output().get("T3-Idea").cloned().unwrap_or_default();
        assert!(o.contains("publishing problems: a.typoscript"), "{o}");
    }
}
