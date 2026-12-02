//! Whole-corpus audit against a real TYPO3 project, through the plugin's own entry points.
//!
//! Ignored by default. Run with:
//! `T3_AUDIT_ROOT=<project root> T3_AUDIT_OUT=<report file> cargo test --release --test audit -- --ignored --nocapture`
//!
//! It loads every relevant file of the project into the SDK mock host, delivers the
//! `file-opened` event (which builds the indexes in the background path), then calls every
//! editor entry point on every file: diagnostics, line markers, links, semantic tokens, syntax,
//! and definition, completion and hover at interesting offsets. It reports panics, the slowest
//! calls and every diagnostic with its line, so false positives can be reviewed. The report
//! holds project content: write it outside the repository.

use std::collections::BTreeMap;
use std::fmt::Write as _;
use std::panic::{AssertUnwindSafe, catch_unwind};
use std::path::Path;
use std::time::{Duration, Instant};

use openidea_plugin::diagnostics::{DiagnosticsProvider, Document};
use openidea_plugin::hover::HoverProvider;
use openidea_plugin::language_features::LanguageFeatures;
use openidea_plugin::mock::MockHost;
use openidea_plugin::providers::Providers;
use openidea_plugin::semantic_tokens::SemanticTokens;
use openidea_plugin::syntax::SyntaxProvider;
use openidea_plugin::{Event, Plugin, text};
use t3idea_plugin::T3Idea;

/// Language id the host gives a file, for the files the plugin cares about.
fn language(path: &str) -> Option<&'static str> {
    let name = path.rsplit('/').next()?;
    Some(match name.rsplit_once('.')?.1 {
        "typoscript" => "typoscript",
        "tsconfig" => "tsconfig",
        "html" => "html",
        "xlf" | "xliff" => "xml",
        "php" => "php",
        "yaml" | "yml" => "yaml",
        "json" if name == "composer.json" => "json",
        "txt" if name == "setup.txt" || name == "constants.txt" => "typoscript",
        _ => return None,
    })
}

/// Files of `root` tracked by git (the host skips ignored files too).
fn tracked(root: &Path) -> Vec<String> {
    let out = std::process::Command::new("git")
        .arg("-C")
        .arg(root)
        .args(["ls-files", "-z"])
        .output()
        .expect("git ls-files");
    String::from_utf8_lossy(&out.stdout)
        .split('\0')
        .filter(|s| !s.is_empty())
        .map(|s| format!("{}/{s}", root.display()))
        .collect()
}

/// Offsets worth asking definition, completion and hover at: just inside every interesting token.
fn probes(src: &str) -> Vec<usize> {
    const NEEDLES: [&str; 14] = [
        "{$",
        "EXT:",
        "LLL:",
        "partial=\"",
        "section=\"",
        "name=\"",
        "<f:",
        "{f:",
        "key=\"",
        "@import '",
        "< ",
        "=< ",
        "'foreign_table' => '",
        "identifier=\"",
    ];
    let mut out: Vec<usize> = NEEDLES
        .iter()
        .flat_map(|n| src.match_indices(n).map(move |(i, _)| i + n.len()))
        .filter(|&i| src.is_char_boundary(i))
        .collect();
    out.sort_unstable();
    out.dedup();
    out.truncate(60);
    out
}

#[derive(Default)]
struct Stats {
    calls: usize,
    total: Duration,
    worst: Vec<(Duration, String)>,
}

impl Stats {
    fn add(&mut self, took: Duration, what: String) {
        self.calls += 1;
        self.total += took;
        self.worst.push((took, what));
        self.worst.sort_by_key(|w| std::cmp::Reverse(w.0));
        self.worst.truncate(5);
    }
}

fn timed<T>(
    stats: &mut BTreeMap<&'static str, Stats>,
    kind: &'static str,
    what: &str,
    f: impl FnOnce() -> T,
) -> Result<T, String> {
    let start = Instant::now();
    let out = catch_unwind(AssertUnwindSafe(f));
    stats
        .entry(kind)
        .or_default()
        .add(start.elapsed(), what.to_string());
    out.map_err(|e| {
        e.downcast_ref::<String>()
            .cloned()
            .or_else(|| e.downcast_ref::<&str>().map(|s| s.to_string()))
            .unwrap_or_default()
    })
}

#[test]
#[ignore = "needs T3_AUDIT_ROOT; reads a real project"]
fn audit_real_project() {
    let Ok(root) = std::env::var("T3_AUDIT_ROOT") else {
        eprintln!("T3_AUDIT_ROOT unset: skipped");
        return;
    };
    let out_path = std::env::var("T3_AUDIT_OUT").expect("T3_AUDIT_OUT");
    let root = Path::new(&root);
    let mock = MockHost::install();
    mock.set_project_root(Some(&root.display().to_string()));
    let mut docs = Vec::new();
    for path in tracked(root) {
        let Some(lang) = language(&path) else {
            continue;
        };
        let Ok(src) = std::fs::read_to_string(&path) else {
            continue;
        };
        mock.add_file(&path, &src);
        docs.push((path, lang, src));
    }
    let mut stats: BTreeMap<&'static str, Stats> = BTreeMap::new();
    let mut report = String::new();
    let mut panics = Vec::new();
    let mut codes: BTreeMap<String, Vec<String>> = BTreeMap::new();

    let warm_start = Instant::now();
    if let Err(e) = timed(&mut stats, "warm", "file-opened", || {
        T3Idea.handle_events(&[Event::FileOpened(docs[0].0.clone())], &mock.invocation());
    }) {
        panics.push(format!("warm: {e}"));
    }
    let warm = warm_start.elapsed();

    let mut plugin = T3Idea;
    for (path, lang, src) in &docs {
        let doc = Document {
            path: path.clone(),
            language: (*lang).into(),
            version: 1,
            text: src.clone(),
        };
        let rel = path
            .strip_prefix(&format!("{}/", root.display()))
            .unwrap_or(path);
        let mut run = |kind: &'static str, f: &mut dyn FnMut() -> usize| {
            if let Err(e) = timed(&mut stats, kind, rel, &mut *f) {
                panics.push(format!("{kind} {rel}: {e}"));
            }
        };
        let mut diags = Vec::new();
        run("diagnostics", &mut || {
            diags = plugin.diagnostics(&doc);
            diags.len()
        });
        for d in &diags {
            let line = src
                .lines()
                .nth(d.range.start.line as usize)
                .unwrap_or("")
                .trim();
            let line: String = line.chars().take(140).collect();
            codes
                .entry(d.code.clone().unwrap_or_default())
                .or_default()
                .push(format!(
                    "{rel}:{} {} | {line}",
                    d.range.start.line + 1,
                    d.message
                ));
        }
        run("line_markers", &mut || plugin.line_markers(&doc).len());
        run("document_links", &mut || plugin.document_links(&doc).len());
        if *lang == "html" {
            run("semantic_tokens", &mut || {
                plugin.semantic_tokens(&doc).len()
            });
        }
        if matches!(*lang, "typoscript" | "tsconfig") {
            run("highlights", &mut || plugin.highlights(lang, src).len());
            run("folding", &mut || {
                SyntaxProvider::folding(&mut plugin, lang, src).len()
            });
            run("outline", &mut || plugin.outline(lang, src).len());
        }
        for offset in probes(src) {
            let at = text::position(src, offset);
            let what = format!("{rel}:{}:{}", at.line + 1, at.character + 1);
            if let Err(e) = timed(&mut stats, "definition", &what, || {
                plugin.definition(&doc, at).len()
            }) {
                panics.push(format!("definition {what}: {e}"));
            }
            if let Err(e) = timed(&mut stats, "completion", &what, || {
                plugin.completion(&doc, at, None).len()
            }) {
                panics.push(format!("completion {what}: {e}"));
            }
            if let Err(e) = timed(&mut stats, "hover", &what, || {
                plugin.hover(&doc, at).is_some()
            }) {
                panics.push(format!("hover {what}: {e}"));
            }
        }
    }

    let _ = writeln!(
        report,
        "# T3-Idea audit\n\nfiles: {}  warm: {} ms\n",
        docs.len(),
        warm.as_millis()
    );
    let _ = writeln!(
        report,
        "## Calls (release build, mock host: host-call cost not included)\n"
    );
    for (kind, s) in &stats {
        let _ = writeln!(
            report,
            "- {kind}: {} calls, mean {:.2} ms, worst: {}",
            s.calls,
            s.total.as_secs_f64() * 1000.0 / s.calls.max(1) as f64,
            s.worst
                .iter()
                .map(|(d, w)| format!("{:.1} ms {w}", d.as_secs_f64() * 1000.0))
                .collect::<Vec<_>>()
                .join("; ")
        );
    }
    let _ = writeln!(report, "\n## Panics: {}\n", panics.len());
    for p in &panics {
        let _ = writeln!(report, "- {p}");
    }
    let _ = writeln!(report, "\n## Diagnostics by code\n");
    for (code, list) in &codes {
        let _ = writeln!(report, "### {code}: {}\n", list.len());
        for item in list {
            let _ = writeln!(report, "- {item}");
        }
        let _ = writeln!(report);
    }
    std::fs::write(&out_path, &report).expect("write report");
    eprintln!(
        "files {} warm {} ms panics {} codes {:?}",
        docs.len(),
        warm.as_millis(),
        panics.len(),
        codes
            .iter()
            .map(|(c, l)| (c.as_str(), l.len()))
            .collect::<Vec<_>>()
    );
}
