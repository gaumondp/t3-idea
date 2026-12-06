//! Debug mode: setting `debug.enabled`, anomaly notes and the copyable report.
//!
//! Only anomalies are recorded, never every call. A note goes to the Output tab `T3-Idea`, to
//! the IDE log (Info, so it shows without `RUST_LOG`) and to an in-memory ring that the
//! command `debug-report` copies. Output tabs are write-only for a plugin, hence the ring.
//! shortcut: the ring is lost when the host reclaims the idle plugin; keep it in the plugin
//! folder if reports from long sessions turn out to miss anomalies.

use std::cell::{Cell, RefCell};
use std::collections::VecDeque;

use openidea_plugin::{Context, Error, LogLevel, NotificationLevel, host};

/// Output tab the notes go to.
pub const CHANNEL: &str = "T3-Idea";
/// Where users report a problem.
pub const ISSUES_URL: &str = "https://github.com/gaumondp/t3-idea/issues";

/// Notes kept for the report.
const RING: usize = 50;
/// Notes written to the Output tab per plugin instance, so a loop cannot flood it.
const MAX_WRITES: usize = 200;
/// The plugin's own settings, shown in the report.
const SETTINGS: [&str; 5] = [
    "target",
    "fluidNamespaces",
    "labelCalls",
    "conformance.enabled",
    "debug.enabled",
];

thread_local! {
    static RING_LINES: RefCell<VecDeque<String>> = const { RefCell::new(VecDeque::new()) };
    static WRITES: Cell<usize> = const { Cell::new(0) };
    static CONTEXT: RefCell<Option<Context>> = const { RefCell::new(None) };
}

/// Remembers what `activate` received, for the report.
pub fn remember(ctx: &Context) {
    CONTEXT.with(|c| *c.borrow_mut() = Some(ctx.clone()));
}

/// Records one anomaly when the debug mode is on. Paths in `detail` are cut to their last
/// segment, so a report never carries a user's directory names.
pub fn note(kind: &str, detail: &str) {
    if !crate::settings::debug_enabled() {
        return;
    }
    let line = format!("{kind}: {}", redact(detail));
    let fresh = RING_LINES.with(|r| {
        let mut r = r.borrow_mut();
        if r.contains(&line) {
            return false;
        }
        if r.len() == RING {
            r.pop_front();
        }
        r.push_back(line.clone());
        true
    });
    if !fresh {
        return;
    }
    host::log(LogLevel::Info, &line);
    let writes = WRITES.get();
    if writes < MAX_WRITES {
        WRITES.set(writes + 1);
        let _ = host::output_append(CHANNEL, &format!("{line}\n"));
    } else if writes == MAX_WRITES {
        WRITES.set(writes + 1);
        let _ = host::output_append(
            CHANNEL,
            "further anomalies are not shown here; the debug report has the latest ones\n",
        );
    }
}

/// Words with a `/` or `\` keep only their last segment.
fn redact(text: &str) -> String {
    text.split(' ')
        .map(|w| match w.rfind(['/', '\\']) {
            Some(i) => &w[i + 1..],
            None => w,
        })
        .collect::<Vec<_>>()
        .join(" ")
}

/// Notes a highlight answer that looks wrong: an unknown language, or no token for a text that
/// has content.
pub fn check_highlights(language: &str, text: &str, tokens: usize) {
    if !matches!(language, "typoscript" | "tsconfig") {
        note("highlights", &format!("unknown language {language}"));
    } else if tokens == 0 && !text.trim().is_empty() {
        note(
            "highlights",
            &format!("no token for {language} text of {} bytes", text.len()),
        );
    }
}

/// The text a user pastes in an issue.
pub fn report() -> String {
    let (version, api, caps) = CONTEXT.with(|c| match &*c.borrow() {
        Some(c) => (
            c.plugin_version.clone(),
            c.api_version.clone(),
            c.capabilities.join(", "),
        ),
        None => ("unknown".into(), "unknown".into(), "unknown".into()),
    });
    let settings: Vec<String> = SETTINGS
        .iter()
        .map(|k| format!("{k}={}", host::setting(k).unwrap_or_else(|| "unset".into())))
        .collect();
    let notes: Vec<String> = RING_LINES.with(|r| r.borrow().iter().cloned().collect());
    let anomalies = if notes.is_empty() {
        "no anomaly recorded (the plugin cannot see calls the host never made)".to_string()
    } else {
        notes.join("\n")
    };
    format!(
        "T3-Idea debug report\n\
         plugin: {version}\n\
         host API: {api}\n\
         capabilities: {caps}\n\
         debug mode: {}\n\
         settings: {}\n\
         anomalies:\n{anomalies}\n\n\
         To help the developer, open an issue at {ISSUES_URL} and paste this report. \
         Add your OpenIDEA version, your operating system and whether the project is open in a \
         remote window (WSL, SSH, container).\n",
        if crate::settings::debug_enabled() {
            "on"
        } else {
            "off"
        },
        settings.join(", "),
    )
}

/// Command `debug-report`: shows the report in the Output tab and copies it to the clipboard
/// (when the clipboard capability is refused, the tab is the only copy).
pub fn run_report() -> Result<Option<String>, Error> {
    let text = report();
    // The Output tab (titled "Output: T3-Idea") only opens when a plugin reveals it.
    let _ = host::output_append(CHANNEL, &text);
    let _ = host::output_reveal(CHANNEL);
    match host::copy_to_clipboard(&text) {
        Ok(()) => host::notify(
            NotificationLevel::Info,
            "T3-Idea debug report copied",
            &format!("Paste it in a new issue to help the developer: {ISSUES_URL}"),
        ),
        Err(_) => {
            host::notify(
                NotificationLevel::Warning,
                "T3-Idea debug report not copied",
                &format!(
                    "The clipboard capability is not granted (Settings > Plugins > T3-Idea). \
                     Copy the report from the T3-Idea Output tab and paste it in a new issue: {ISSUES_URL}"
                ),
            );
        }
    }
    Ok(None)
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    fn on(mock: &MockHost) {
        mock.set_setting("debug.enabled", "true");
    }

    fn output(mock: &MockHost) -> String {
        mock.output().get(CHANNEL).cloned().unwrap_or_default()
    }

    fn infos(mock: &MockHost) -> Vec<String> {
        mock.logs()
            .into_iter()
            .filter(|(l, _)| *l == openidea_plugin::LogLevel::Info)
            .map(|(_, m)| m)
            .collect()
    }

    #[test]
    fn dbg2_disabled_note_writes_nothing() {
        let mock = MockHost::install();
        note("slow", "x: 90 ms");
        assert!(output(&mock).is_empty());
        assert!(infos(&mock).is_empty());
        assert!(!report().contains("x: 90 ms"));
    }

    #[test]
    fn dbg2_enabled_note_reaches_output_log_and_report() {
        let mock = MockHost::install();
        on(&mock);
        note("slow editor call", "highlights: 90 ms");
        assert_eq!(output(&mock), "slow editor call: highlights: 90 ms\n");
        assert_eq!(infos(&mock), ["slow editor call: highlights: 90 ms"]);
        assert!(report().contains("slow editor call: highlights: 90 ms"));
    }

    #[test]
    fn dbg2_same_note_is_kept_once() {
        let mock = MockHost::install();
        on(&mock);
        note("indexing", "no TYPO3 extension found");
        note("indexing", "no TYPO3 extension found");
        assert_eq!(output(&mock).lines().count(), 1);
    }

    #[test]
    fn dbg2_ring_keeps_the_last_fifty_and_output_is_capped() {
        let mock = MockHost::install();
        on(&mock);
        for i in 0..250 {
            note("k", &format!("n{i}"));
        }
        let r = report();
        assert!(r.contains("k: n249"));
        assert!(!r.contains("k: n199\n"), "older than the last 50");
        assert!(output(&mock).lines().count() <= MAX_WRITES + 1);
    }

    #[test]
    fn dbg2_paths_are_cut_to_the_file_name() {
        let mock = MockHost::install();
        on(&mock);
        note(
            "slow editor call",
            "diagnostics /home/ann/secret/site/setup.typoscript: 80 ms",
        );
        let r = report();
        assert!(r.contains("diagnostics setup.typoscript: 80 ms"));
        assert!(!r.contains("secret"));
        assert!(!output(&mock).contains("secret"));
        assert!(!infos(&mock).concat().contains("secret"));
    }

    #[test]
    fn dbg3_report_has_versions_capabilities_settings_and_hint() {
        let mock = MockHost::install();
        mock.set_setting("target", "\"14\"");
        remember(&Context {
            plugin_id: "t3idea.t3-idea".into(),
            plugin_version: "9.9.9".into(),
            api_version: "1.19".into(),
            capabilities: vec!["project.read".into(), "events".into()],
        });
        let r = report();
        assert!(r.contains("plugin: 9.9.9"));
        assert!(r.contains("host API: 1.19"));
        assert!(r.contains("capabilities: project.read, events"));
        assert!(r.contains("debug mode: off"));
        assert!(r.contains("target=\"14\""));
        assert!(r.contains("no anomaly recorded"));
        assert!(r.contains(ISSUES_URL));
        assert!(r.contains("OpenIDEA version"));
    }

    #[test]
    fn dbg4_highlight_anomalies() {
        let mock = MockHost::install();
        on(&mock);
        check_highlights("typoscript", "page = PAGE", 3);
        check_highlights("typoscript", "  \n", 0);
        check_highlights("tsconfig", "", 0);
        assert!(
            output(&mock).is_empty(),
            "fine answers and blank text are not anomalies"
        );
        check_highlights("typoscript", "page = PAGE", 0);
        check_highlights("html", "<p>", 2);
        let o = output(&mock);
        assert!(o.contains("highlights: no token for typoscript text of 11 bytes"));
        assert!(o.contains("highlights: unknown language html"));
    }

    #[test]
    fn dbg7_command_copies_the_report_when_the_clipboard_is_granted() {
        let mock = MockHost::install().with_capabilities(&["project.read", "events", "clipboard"]);
        assert_eq!(run_report().unwrap(), None);
        let copied = mock.clipboard().expect("copied");
        assert!(copied.contains("T3-Idea debug report"));
        let n = mock.notifications();
        assert_eq!(n.len(), 1);
        assert!(n[0].body.contains(ISSUES_URL));
        assert!(
            output(&mock).contains("T3-Idea debug report"),
            "the Output tab that the command opens shows the report too"
        );
    }

    #[test]
    fn dbg7_command_falls_back_to_the_output_tab_without_the_clipboard() {
        let mock = MockHost::install().with_capabilities(&["project.read", "events"]);
        assert_eq!(run_report().unwrap(), None);
        assert!(mock.clipboard().is_none());
        assert!(output(&mock).contains("T3-Idea debug report"));
        // The reveal call has no mock accessor: checked by hand (see the plan).
        let n = mock.notifications();
        assert_eq!(n.len(), 1);
        assert!(n[0].body.contains("clipboard"));
    }
}
