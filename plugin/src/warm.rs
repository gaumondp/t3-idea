//! Background indexing: builds every project index outside editor calls, from events (file
//! opened, files changed, every 60 s), inside a host task (which may run 60 s instead of 5 s).

use std::collections::BTreeSet;
use std::time::Instant;

use openidea_plugin::host::{self, Project};
use openidea_plugin::{Event, FilesChanged, LogLevel};

use crate::{ext, fluid, index, navigation, services, ts_nav};

/// Kinds of index `warm` builds, in order; each one may use the ones before it.
const KINDS: [&str; 5] = [
    "extensions",
    "typoscript",
    "fluid",
    "services",
    "navigation",
];

/// Kinds of index whose builds read the content of the file `path` (besides the listing).
/// A modified file only makes these stale; any other kind keeps its value.
fn kinds_reading(path: &str) -> &'static [&'static str] {
    let name = path.rsplit('/').next().unwrap_or(path);
    let ext = name.rsplit_once('.').map_or("", |(_, e)| e);
    match (name, ext) {
        ("composer.json", _) => &KINDS,
        ("ext_localconf.php", _) => &["fluid"],
        ("Services.yaml", _) => &["services"],
        ("Icons.php", _) => &["navigation"],
        (n, "php") if n.ends_with("Routes.php") => &["navigation"],
        ("settings.yaml" | "settings.definitions.yaml", _) => &["typoscript"],
        ("setup.txt" | "constants.txt", _) | (_, "typoscript" | "tsconfig") => &["typoscript"],
        // Usage searches (gutter markers of partials and layouts) read templates.
        (_, "html") => &["navigation"],
        _ => &[],
    }
}

/// For a `files-changed` batch that creates and removes nothing, moves to its generation every
/// kind of index none of its files is read by (the listing included) and returns whether some
/// kind still needs a rebuild. Otherwise marks the project dirty and returns true.
// shortcut: a structure change that bumps the generation without a `files-changed` event is
// seen at the next relevant change or at a stale editor call; track it if that misses updates.
fn needs_rebuild(project: &Project, c: &FilesChanged) -> bool {
    // An editor saving atomically replaces the file: the host reports it created, and the
    // temporary file it wrote first removed. Against the stored listing, a created file that
    // was listed is a modification and a removed file never listed changes nothing.
    let listed = |p: &String| index::listed(project, p);
    let new_file = c.created.iter().any(|p| listed(p) != Some(true));
    let gone_file = c.removed.iter().any(|p| listed(p) != Some(false));
    let generation = match c.generation {
        Some(g) if !new_file && !gone_file => g,
        _ => {
            index::mark_dirty(project);
            return true;
        }
    };
    let read: BTreeSet<&str> = c
        .modified
        .iter()
        .chain(&c.created)
        .flat_map(|p| kinds_reading(p))
        .copied()
        .collect();
    let kept: Vec<&'static str> = ["files"]
        .into_iter()
        .chain(KINDS)
        .filter(|k| !read.contains(k))
        .collect();
    if !index::adopt(project, &kept, generation) {
        index::mark_dirty(project);
        return true;
    }
    if read.is_empty() {
        return false;
    }
    index::mark_dirty(project);
    true
}

thread_local! {
    /// What the last event batch was, for the log line of the indexing it starts.
    static CAUSE: std::cell::RefCell<String> = const { std::cell::RefCell::new(String::new()) };
}

/// Short description of `event` for the log: kind, and for file changes the counts and the
/// first path.
fn describe(event: &Event) -> String {
    match event {
        Event::FilesChanged(c) => {
            let first = c.created.iter().chain(&c.modified).chain(&c.removed).next();
            format!(
                "files-changed ({} created, {} modified, {} removed: {})",
                c.created.len(),
                c.modified.len(),
                c.removed.len(),
                first.map_or("", String::as_str)
            )
        }
        Event::FileOpened(_) => "file-opened".into(),
        Event::FileSaved(_) => "file-saved".into(),
        Event::EditorFocused(_) => "editor-focused".into(),
        Event::Scheduled => "scheduled".into(),
        _ => "other event".into(),
    }
}

/// Project roots the events concern, plus the ones editor calls asked for.
pub fn projects_of(events: &[Event]) -> BTreeSet<String> {
    let mut roots = index::take_pending();
    let mut cause: Vec<String> = events.iter().map(describe).collect();
    if !roots.is_empty() {
        cause.push("editor request".into());
    }
    CAUSE.with(|c| *c.borrow_mut() = cause.join(", "));
    for event in events {
        let root = match event {
            Event::FileOpened(path) | Event::FileSaved(path) => {
                host::project_of(path).and_then(|p| p.root().ok())
            }
            Event::FilesChanged(c) => {
                let root = c.project.clone().or_else(|| {
                    c.modified
                        .iter()
                        .chain(&c.created)
                        .chain(&c.removed)
                        .find_map(|p| host::project_of(p).and_then(|p| p.root().ok()))
                });
                let project = root.as_deref().and_then(host::project_of);
                // Nothing to rebuild for this change: the indexes moved to its generation.
                match project {
                    Some(p) if !needs_rebuild(&p, c) => None,
                    _ => root,
                }
            }
            Event::EditorFocused(Some(path)) => host::project_of(path).and_then(|p| p.root().ok()),
            Event::Scheduled => {
                roots.extend(
                    host::projects()
                        .unwrap_or_default()
                        .iter()
                        .filter_map(|p| p.root().ok()),
                );
                None
            }
            _ => None,
        };
        roots.extend(root);
    }
    roots
}

/// Whether every index of `project` is built for its current generation.
pub fn is_fresh(project: &Project) -> bool {
    KINDS.iter().all(|k| index::is_fresh(k, project))
}

/// What [`warm`] did.
#[derive(Debug, PartialEq)]
pub enum Warmed {
    /// Every index is built for the current generation; `built` when this call built some.
    Indexed { built: bool },
    /// The project has no TYPO3 extension: nothing was indexed.
    NotTypo3,
    /// The user cancelled the task: some indexes may be missing or stale.
    Cancelled,
}

/// Opens the indexing task, shown with the IDE's background tasks; dropping it ends it.
fn begin() -> host::Task {
    host::begin_task("T3-Idea: indexing the TYPO3 project", true)
}

/// Builds the stale indexes of `project` in a host task and runs queued usage searches. Does
/// nothing when everything is fresh and nothing is queued, so a 60 s tick costs one check.
pub fn warm(project: &Project) -> Warmed {
    let queued = navigation::queued(project);
    if is_fresh(project) && queued == 0 {
        index::clean(project);
        return Warmed::Indexed { built: false };
    }
    // A project without a TYPO3 extension has nothing to index: no other scan. The extension
    // map stays cached, so later ticks cost one check without a task.
    let ext_stale = !index::is_fresh("extensions", project);
    // Rebuilding the map lists the whole project, which can take seconds; an event has 5 s,
    // a call with an open task 60 s (OpenIDEA "Background work"). So the task opens first.
    let early = ext_stale.then(begin);
    // The total starts here, so it includes the extension map built by the check below.
    let start = Instant::now();
    let ext_start = start;
    if ext::cached_extensions(project).is_ok_and(|m| m.keys().is_empty()) {
        let root = project.root().unwrap_or_default();
        crate::debug::note("indexing", &format!("no TYPO3 extension found in {root}"));
        return Warmed::NotTypo3;
    }
    let ext_ms = ext_start.elapsed().as_millis();
    let root = project.root().unwrap_or_default();
    let task = early.unwrap_or_else(begin);
    type Step = (&'static str, fn(&Project));
    let steps: [Step; 5] = [
        ("extensions", |p| {
            let _ = ext::cached_extensions(p);
        }),
        ("typoscript", |p| {
            ts_nav::index_for(p);
        }),
        ("fluid", |p| {
            let _ = fluid::cached_index(p);
        }),
        ("services", services::warm),
        ("navigation", |p| {
            navigation::warm(p);
        }),
    ];
    let total = steps.len() as u32;
    // What was rebuilt and how long it took, for the log line: "extensions 12 ms, navigation 40 ms".
    let mut rebuilt = Vec::new();
    for (i, (name, step)) in steps.iter().enumerate() {
        if task.is_cancelled() {
            return Warmed::Cancelled;
        }
        task.report(i as u32, Some(total), Some(name));
        let t = Instant::now();
        let stale = match *name {
            // Built by the TYPO3 check above, with the file listing.
            "extensions" => ext_stale,
            "navigation" => !index::is_fresh(name, project) || queued > 0,
            _ => !index::is_fresh(name, project),
        };
        step(project);
        if stale {
            let ms = if *name == "extensions" {
                ext_ms
            } else {
                t.elapsed().as_millis()
            };
            rebuilt.push(format!("{name} {ms} ms"));
        }
    }
    index::clean(project);
    host::log(
        LogLevel::Info,
        &format!(
            "indexed {root} in {} ms: {} ({queued} usage searches) after {}",
            start.elapsed().as_millis(),
            rebuilt.join(", "),
            CAUSE.with(|c| c.borrow().clone())
        ),
    );
    Warmed::Indexed { built: true }
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    const COMPOSER: &str = r#"{"name":"v/e","type":"typo3-cms-extension","extra":{"typo3/cms":{"extension-key":"e"}}}"#;

    #[test]
    fn dbg5_a_project_without_extension_is_noted() {
        let mock = MockHost::install();
        mock.set_setting("debug.enabled", "true");
        mock.set_project_root(Some("/work/site"));
        mock.add_file("/work/site/readme.txt", "x");
        let p = host::project_of("/work/site/readme.txt").expect("project");
        assert_eq!(warm(&p), Warmed::NotTypo3);
        let o = mock.output().get("T3-Idea").cloned().unwrap_or_default();
        assert!(
            o.contains("indexing: no TYPO3 extension found in site"),
            "{o}"
        );
    }

    #[test]
    fn events_name_the_projects_to_index() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        let roots = projects_of(&[Event::FileOpened("/p/a.typoscript".into())]);
        assert_eq!(roots, BTreeSet::from(["/p".to_string()]));
        let changed = Event::FilesChanged(FilesChanged {
            project: Some("/p".into()),
            generation: None,
            created: vec![],
            modified: vec!["/p/x".into()],
            removed: vec![],
        });
        assert_eq!(projects_of(&[changed]).len(), 1);
        assert!(projects_of(&[Event::FileOpened("/elsewhere/a".into())]).is_empty());
    }

    /// A `files-changed` event as the host sends it: with the generation it bumped to.
    fn changed(created: &[&str], modified: &[&str]) -> Event {
        changed_full(created, modified, &[])
    }

    fn changed_full(created: &[&str], modified: &[&str], removed: &[&str]) -> Event {
        let list = |l: &[&str]| l.iter().map(|s| s.to_string()).collect();
        let p = host::project_of("/p/a").expect("project");
        Event::FilesChanged(FilesChanged {
            project: Some("/p".into()),
            generation: p.generation().ok(),
            created: list(created),
            modified: list(modified),
            removed: list(removed),
        })
    }

    const TEMPLATE: &str = "/p/packages/e/Resources/Private/A.html";

    #[test]
    fn an_atomic_save_is_a_modification_not_a_new_file() {
        let mock = MockHost::install();
        let p = indexed_then_changed(&mock);
        // Measured in OpenIDEA: saving reports the replaced file as created, then a batch
        // with the file created and a temporary file removed.
        projects_of(&[changed(&[TEMPLATE], &[])]);
        assert!(index::is_fresh("files", &p), "the listing did not change");
        assert!(index::is_fresh("typoscript", &p));
        assert!(!index::is_fresh("navigation", &p));
        warm(&p);
        mock.bump_project_generation("/p");
        let p = host::project_of("/p/a").expect("project");
        projects_of(&[changed_full(
            &[TEMPLATE],
            &[],
            &["/p/packages/e/.A.html.tmp"],
        )]);
        assert!(
            index::is_fresh("files", &p),
            "a file never listed was removed"
        );
        assert!(index::is_fresh("fluid", &p));
    }

    /// An indexed project, then a file change that bumps the generation.
    fn indexed_then_changed(mock: &MockHost) -> Project {
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/e/composer.json", COMPOSER);
        mock.add_file(TEMPLATE, "<f:render partial=\"Row\"/>");
        warm(&host::project_of("/p/a").expect("project"));
        mock.bump_project_generation("/p");
        host::project_of("/p/a").expect("project")
    }

    #[test]
    fn the_log_line_names_the_rebuilt_indexes() {
        let mock = MockHost::install();
        let p = indexed_then_changed(&mock);
        let first = mock.logs().last().map(|l| l.1.clone()).unwrap_or_default();
        assert!(
            first.contains("extensions") && first.contains("navigation"),
            "{first}"
        );
        for root in projects_of(&[changed(&[], &["/p/packages/e/Resources/Private/A.html"])]) {
            warm(&host::project_of(&root).expect("project"));
        }
        let line = mock.logs().last().map(|l| l.1.clone()).unwrap_or_default();
        assert!(line.contains("navigation"), "{line}");
        assert!(
            line.contains("after files-changed (0 created, 1 modified, 0 removed: /p/packages/e/Resources/Private/A.html)"),
            "the cause is named: {line}"
        );
        assert!(
            !line.contains("typoscript") && !line.contains("fluid"),
            "{line}"
        );
        assert!(is_fresh(&p));
    }

    #[test]
    fn a_change_no_index_reads_rebuilds_nothing() {
        let mock = MockHost::install();
        let p = indexed_then_changed(&mock);
        let roots = projects_of(&[changed(&[], &["/p/README.md", "/p/var/log/x.log"])]);
        assert!(is_fresh(&p), "every index kept at the new generation");
        for root in roots {
            warm(&host::project_of(&root).expect("project"));
        }
        assert_eq!(mock.tasks().len(), 1, "no second indexing task");
    }

    #[test]
    fn a_modified_template_rebuilds_only_the_indexes_that_read_templates() {
        let mock = MockHost::install();
        let p = indexed_then_changed(&mock);
        let roots = projects_of(&[changed(&[], &["/p/packages/e/Resources/Private/A.html"])]);
        assert_eq!(roots.len(), 1);
        for kind in ["files", "extensions", "typoscript", "fluid", "services"] {
            assert!(index::is_fresh(kind, &p), "{kind} kept");
        }
        assert!(
            !index::is_fresh("navigation", &p),
            "usage searches read templates"
        );
        warm(&p);
        assert!(is_fresh(&p));
    }

    #[test]
    fn a_created_file_or_a_dirty_state_keeps_the_full_rebuild() {
        let mock = MockHost::install();
        let p = indexed_then_changed(&mock);
        projects_of(&[changed(&["/p/README.md"], &[])]);
        assert!(!index::is_fresh("files", &p), "the listing changed");
        // Indexes of different generations: an earlier change was not indexed yet.
        let fresh = |k| index::is_fresh(k, &p);
        assert!(!fresh("typoscript"));
        mock.bump_project_generation("/p");
        let p = host::project_of("/p/a").expect("project");
        projects_of(&[changed(&[], &["/p/README.md"])]);
        assert!(!is_fresh(&p), "nothing adopted over an unindexed change");
    }

    #[test]
    fn the_typo3_check_runs_inside_a_task_only_when_the_extension_map_is_rebuilt() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/package.json", "{}");
        mock.add_file("/p/composer.json", r#"{"name":"v/app","type":"project"}"#);
        let p = host::project_of("/p/a").expect("project");
        // Listing a large project for composer.json files can take seconds; outside a task
        // an event only has 5 s (OpenIDEA 0.1.59 log: "events: timed out after 5s").
        assert_eq!(warm(&p), Warmed::NotTypo3);
        assert_eq!(
            mock.tasks().len(),
            1,
            "the extension map is built inside a task"
        );
        assert_eq!(warm(&p), Warmed::NotTypo3);
        assert_eq!(
            mock.tasks().len(),
            1,
            "a cached map is checked without a task"
        );
        // Adding an extension makes the next event index the project.
        mock.add_file("/p/packages/e/composer.json", COMPOSER);
        mock.bump_project_generation("/p");
        let p = host::project_of("/p/a").expect("project");
        warm(&p);
        assert_eq!(
            mock.tasks().len(),
            2,
            "one task for the rebuilt map and the indexes"
        );
        assert!(is_fresh(&p));
    }

    #[test]
    fn warm_builds_every_index_in_a_task_then_does_nothing_while_fresh() {
        let mock = MockHost::install();
        mock.set_project_root(Some("/p"));
        mock.add_file("/p/packages/e/composer.json", COMPOSER);
        let p = host::project_of("/p/a").expect("project");
        assert!(!is_fresh(&p));
        warm(&p);
        assert!(is_fresh(&p), "all kinds are built");
        assert_eq!(mock.tasks().len(), 1, "the work ran inside one host task");
        warm(&p);
        assert_eq!(mock.tasks().len(), 1, "a fresh project opens no task");
    }
}
