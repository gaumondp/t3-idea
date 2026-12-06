//! Keeps editor calls within the host budget (results after 50 ms are dropped, a call still
//! running at 500 ms crashes the plugin).
//!
//! Rule: an editor call (a provider: diagnostics, completion, definition, hover, markers...)
//! never builds a project index. It uses the cached index, even when the project changed since,
//! and asks for a rebuild. Indexes are built by [`warm`]'s callers from events (file opened,
//! files changed, every 60 s) inside a background task, where the host allows 60 s.
//!
//! Every cache is keyed by a kind, the project root and `Project::generation()`.

use std::any::Any;
use std::cell::{Cell, RefCell};
use std::collections::{BTreeSet, HashMap};
use std::rc::Rc;
use std::time::Instant;

use openidea_plugin::host::Project;

/// Calls slower than this are logged: the host drops editor results after 50 ms.
pub const SLOW_MS: u128 = 40;
/// An editor call that starts this soon after an indexing most likely waited behind it, and
/// the host, which drops editor results after 50 ms, has already given up on its answer.
pub const QUEUED_MS: u128 = 50;
/// Most files one project listing keeps.
const MAX_FILES: u32 = 200_000;

type Entry = (u64, Rc<dyn Any>);

thread_local! {
    /// Start of the current editor call, `None` outside one. The plugin runs on one thread.
    static EDITOR_SINCE: Cell<Option<Instant>> = const { Cell::new(None) };
    static CACHES: RefCell<HashMap<(&'static str, String), Entry>> = RefCell::new(HashMap::new());
    static PENDING: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
    /// End of the last indexing that built something (see [`QUEUED_MS`]).
    static INDEXED_AT: Cell<Option<Instant>> = const { Cell::new(None) };
    /// Set when an editor call found an index missing (not merely stale): its answer is partial.
    static MISSED: Cell<bool> = const { Cell::new(false) };
    /// Project roots with a file change no completed indexing has seen yet.
    static DIRTY: RefCell<BTreeSet<String>> = const { RefCell::new(BTreeSet::new()) };
}

/// Marks `project` as changed in a way its indexes must see: no [`adopt`] until [`clean`].
pub fn mark_dirty(project: &Project) {
    if let Ok(root) = project.root() {
        DIRTY.with(|d| d.borrow_mut().insert(root));
    }
}

/// Records that every index of `project` was rebuilt after its last change.
pub fn clean(project: &Project) {
    if let Ok(root) = project.root() {
        DIRTY.with(|d| d.borrow_mut().remove(&root));
    }
}

/// Moves the cached values of `kinds` for `project` to `generation` (the one a change event
/// reports, never a later one) without rebuilding them, for a change those indexes do not read.
/// Only when the project is clean: every cached value of it has the same, older generation and
/// no change waits for indexing. Returns whether anything moved.
pub fn adopt(project: &Project, kinds: &[&'static str], generation: u64) -> bool {
    let Ok(root) = project.root() else {
        return false;
    };
    if DIRTY.with(|d| d.borrow().contains(&root)) {
        return false;
    }
    CACHES.with(|c| {
        let mut c = c.borrow_mut();
        let gens: BTreeSet<u64> = c
            .iter()
            .filter(|((_, r), _)| *r == root)
            .map(|(_, (g, _))| *g)
            .collect();
        if gens.len() != 1 || gens.first().is_some_and(|g| *g >= generation) {
            return false;
        }
        let mut moved = false;
        for kind in kinds {
            if let Some(entry) = c.get_mut(&(*kind, root.clone())) {
                entry.0 = generation;
                moved = true;
            }
        }
        moved
    })
}

/// Runs `f` as an editor call named `name`: no index is built inside it. A call slower than
/// [`SLOW_MS`] is logged with its name, so a regression shows in the IDE log.
pub fn editor<T>(name: &str, f: impl FnOnce() -> T) -> T {
    let outer = EDITOR_SINCE.get();
    let start = outer.unwrap_or_else(Instant::now);
    EDITOR_SINCE.set(Some(start));
    if outer.is_none() && queued_behind_indexing() {
        crate::debug::note("call after indexing", name);
    }
    let out = f();
    EDITOR_SINCE.set(outer);
    let ms = start.elapsed().as_millis();
    if outer.is_none() && ms > SLOW_MS {
        log_warn(&format!("slow editor call {name}: {ms} ms"));
        crate::debug::note("slow editor call", &format!("{name}: {ms} ms"));
    }
    out
}

/// Records that an indexing which built something just ended.
pub fn indexing_ended() {
    INDEXED_AT.set(Some(Instant::now()));
}

/// Whether the current call started within [`QUEUED_MS`] of an indexing's end: it most likely
/// waited behind it, past the host's deadline.
pub fn queued_behind_indexing() -> bool {
    INDEXED_AT
        .get()
        .is_some_and(|t| t.elapsed().as_millis() < QUEUED_MS)
}

/// Runs `f` and tells whether it found an index missing, so its answer lacks what that index
/// would have given.
pub fn missed<T>(f: impl FnOnce() -> T) -> (T, bool) {
    let outer = MISSED.replace(false);
    let out = f();
    let missed = MISSED.replace(outer);
    MISSED.set(outer || missed);
    (out, missed)
}

/// Whether the current call is an editor call.
pub fn in_editor() -> bool {
    EDITOR_SINCE.get().is_some()
}

/// The cached value of `kind` for `project`. Outside an editor call a missing or stale value is
/// built with `build` and stored. Inside an editor call nothing is built: the stored value is
/// returned even if stale, or `None`, and the project is marked as needing a rebuild.
pub fn cached<T: 'static>(
    kind: &'static str,
    project: &Project,
    build: impl FnOnce(&Project) -> Option<T>,
) -> Option<Rc<T>> {
    let root = project.root().ok()?;
    let generation = project.generation().unwrap_or(0);
    let hit = CACHES.with(|c| c.borrow().get(&(kind, root.clone())).cloned());
    if let Some((g, value)) = &hit
        && (*g == generation || in_editor())
    {
        if *g != generation {
            request(project);
        }
        return value.clone().downcast::<T>().ok();
    }
    if in_editor() {
        request(project);
        MISSED.set(true);
        return None;
    }
    let value: Rc<dyn Any> = Rc::new(build(project)?);
    CACHES.with(|c| {
        c.borrow_mut()
            .insert((kind, root), (generation, value.clone()))
    });
    value.downcast::<T>().ok()
}

/// The stored value of `kind` for `project`, whatever its generation; never builds.
pub fn peek<T: 'static>(kind: &'static str, project: &Project) -> Option<Rc<T>> {
    let root = project.root().ok()?;
    CACHES
        .with(|c| c.borrow().get(&(kind, root)).map(|(_, v)| v.clone()))?
        .downcast::<T>()
        .ok()
}

/// Whether `kind` is cached for `project` at its current generation.
pub fn is_fresh(kind: &'static str, project: &Project) -> bool {
    let (Ok(root), generation) = (project.root(), project.generation().unwrap_or(0)) else {
        return false;
    };
    CACHES.with(|c| {
        c.borrow()
            .get(&(kind, root))
            .is_some_and(|(g, _)| *g == generation)
    })
}

/// Project roots an editor call wanted rebuilt since the last call, emptied by the call.
pub fn take_pending() -> BTreeSet<String> {
    PENDING.with(|p| std::mem::take(&mut *p.borrow_mut()))
}

/// Marks `project` as needing a rebuild.
pub fn request(project: &Project) {
    if let Ok(root) = project.root() {
        PENDING.with(|p| p.borrow_mut().insert(root));
    }
}

/// Every file of `project`, sorted: one host listing per generation.
fn listing(project: &Project) -> Option<Rc<Vec<String>>> {
    cached("files", project, |p| {
        let mut files = p.find_files("**", MAX_FILES).ok()?;
        files.sort();
        Some(files)
    })
}

/// Files of `project` matching `glob` (relative to the project root, as `Project::find_files`
/// takes it), as absolute paths, sorted, at most `limit`. Served from one cached listing of the
/// project; an editor call without a listing gets nothing.
pub fn find(project: &Project, glob: &str, limit: u32) -> Vec<String> {
    let (Some(files), Ok(root)) = (listing(project), project.root()) else {
        return Vec::new();
    };
    let prefix = format!("{}/", root.trim_end_matches('/'));
    files
        .iter()
        .filter(|f| {
            f.strip_prefix(&prefix)
                .is_some_and(|rel| glob_match(glob, rel))
        })
        .take(limit as usize)
        .cloned()
        .collect()
}

/// Whether the stored listing of `project`, whatever its generation, has `path`; `None`
/// without a listing. Never builds one (unlike [`contains`] outside an editor call).
pub fn listed(project: &Project, path: &str) -> Option<bool> {
    let files = peek::<Vec<String>>("files", project)?;
    Some(files.binary_search_by(|f| f.as_str().cmp(path)).is_ok())
}

/// Whether the cached listing of `project` has the file `path` (absolute). Asks the host
/// nothing; an editor call without a listing gets `false`.
pub fn contains(project: &Project, path: &str) -> bool {
    listing(project).is_some_and(|files| files.binary_search_by(|f| f.as_str().cmp(path)).is_ok())
}

/// Glob match with the host's rules: `*` and `?` stay inside a path segment, `**` crosses
/// segments and `**/` may match nothing.
pub fn glob_match(glob: &str, path: &str) -> bool {
    fn go(p: &[u8], s: &[u8]) -> bool {
        match p {
            [] => s.is_empty(),
            [b'*', b'*', b'/', rest @ ..] => go(rest, s) || (!s.is_empty() && go(p, &s[1..])),
            [b'*', b'*', rest @ ..] => (0..=s.len()).any(|i| go(rest, &s[i..])),
            [b'*', rest @ ..] => (0..=s.len())
                .take_while(|&i| i == 0 || s[i - 1] != b'/')
                .any(|i| go(rest, &s[i..])),
            [b'?', rest @ ..] => !s.is_empty() && s[0] != b'/' && go(rest, &s[1..]),
            [c, rest @ ..] => s.first() == Some(c) && go(rest, &s[1..]),
        }
    }
    go(glob.as_bytes(), path.as_bytes())
}

fn log_warn(message: &str) {
    openidea_plugin::host::log(openidea_plugin::LogLevel::Warn, message);
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::host;
    use openidea_plugin::mock::MockHost;

    fn project(mock: &MockHost) -> Project {
        mock.set_project_root(Some("/p"));
        host::project_of("/p/a.txt").expect("project")
    }

    fn count(p: &Project) -> Option<usize> {
        p.find_files("**", MAX_FILES).ok().map(|v| v.len())
    }

    #[test]
    fn editor_calls_never_build_an_index_and_ask_for_one() {
        let mock = MockHost::install();
        let p = project(&mock);
        mock.add_file("/p/a.txt", "x");
        let got = editor("test", || cached("count", &p, count));
        assert!(got.is_none(), "an editor call must not build");
        assert!(!in_editor(), "the flag is reset after the call");
        assert_eq!(take_pending(), BTreeSet::from(["/p".to_string()]));
        assert!(take_pending().is_empty(), "pending roots are taken once");
        assert_eq!(cached("count", &p, count).as_deref(), Some(&1));
        assert_eq!(
            editor("test", || cached("count", &p, count)).as_deref(),
            Some(&1)
        );
    }

    #[test]
    fn editor_calls_use_a_stale_index_and_background_calls_rebuild_it() {
        let mock = MockHost::install();
        let p = project(&mock);
        mock.add_file("/p/a.txt", "x");
        assert_eq!(cached("count", &p, count).as_deref(), Some(&1));
        mock.add_file("/p/b.txt", "y");
        mock.bump_project_generation("/p");
        let p = host::project_of("/p/a.txt").expect("project");
        assert!(!is_fresh("count", &p));
        let stale = editor("test", || cached("count", &p, count));
        assert_eq!(stale.as_deref(), Some(&1), "the stale value, not a rebuild");
        assert_eq!(take_pending().len(), 1);
        assert_eq!(cached("count", &p, count).as_deref(), Some(&2));
        assert!(is_fresh("count", &p));
    }

    #[test]
    fn dbg4_slow_and_queued_calls_are_noted_fast_ones_are_not() {
        let mock = MockHost::install();
        mock.set_setting("debug.enabled", "true");
        editor("quick", || ());
        assert!(!mock.output().contains_key("T3-Idea"));
        editor("slow one", || {
            std::thread::sleep(std::time::Duration::from_millis(SLOW_MS as u64 + 30))
        });
        indexing_ended();
        editor("after indexing", || ());
        let o = mock.output().get("T3-Idea").cloned().unwrap_or_default();
        assert!(o.contains("slow editor call: slow one: "), "{o}");
        assert!(o.contains("call after indexing: after indexing"), "{o}");
    }

    #[test]
    fn nested_editor_calls_keep_the_outer_flag() {
        let _mock = MockHost::install();
        editor("outer", || {
            editor("inner", || ());
            assert!(in_editor());
        });
        assert!(!in_editor());
    }

    #[test]
    fn find_serves_globs_from_one_listing() {
        let mock = MockHost::install();
        let p = project(&mock);
        mock.add_file("/p/ext/a/composer.json", "{}");
        mock.add_file("/p/composer.json", "{}");
        mock.add_file("/p/ext/a/Configuration/TCA/pages.php", "");
        assert!(editor("test", || find(&p, "**/composer.json", 10)).is_empty());
        assert_eq!(
            find(&p, "**/composer.json", 10),
            ["/p/composer.json", "/p/ext/a/composer.json"]
        );
        // A new file without a new generation stays invisible: the listing is cached.
        mock.add_file("/p/ext/b/composer.json", "{}");
        assert_eq!(editor("test", || find(&p, "**/composer.json", 10)).len(), 2);
        assert_eq!(find(&p, "**/Configuration/TCA/*.php", 10).len(), 1);
        assert_eq!(find(&p, "**/composer.json", 1).len(), 1, "the limit holds");
    }

    #[test]
    fn contains_answers_from_the_listing_without_asking_the_host() {
        let mock = MockHost::install();
        let p = project(&mock);
        mock.add_file("/p/a/Layouts/Main.html", "x");
        assert!(
            !editor("test", || contains(&p, "/p/a/Layouts/Main.html")),
            "no listing yet"
        );
        find(&p, "**", 1); // builds the listing outside an editor call
        mock.add_file("/p/a/Layouts/New.html", "x");
        assert!(editor("test", || contains(&p, "/p/a/Layouts/Main.html")));
        assert!(
            !editor("test", || contains(&p, "/p/a/Layouts/New.html")),
            "the cached listing answers, not the host"
        );
    }

    #[test]
    fn glob_rules_match_the_host() {
        assert!(glob_match("**/composer.json", "composer.json"));
        assert!(glob_match("**/composer.json", "a/b/composer.json"));
        assert!(!glob_match("*/composer.json", "a/b/composer.json"));
        assert!(glob_match("a/*.xlf", "a/de.locallang.xlf"));
        assert!(!glob_match("a/*.xlf", "a/b/x.xlf"));
        assert!(glob_match(
            "**/ViewHelpers/**/*ViewHelper.php",
            "e/Classes/ViewHelpers/Format/DateViewHelper.php"
        ));
        assert!(glob_match(
            "**/ViewHelpers/**/*ViewHelper.php",
            "e/Classes/ViewHelpers/XViewHelper.php"
        ));
        assert!(glob_match("x/?.txt", "x/a.txt"));
        assert!(!glob_match("x/?.txt", "x/ab.txt"));
        assert!(glob_match("**", "a/b/c"));
    }
}
