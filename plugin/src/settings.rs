//! FN-4: the plugin's settings (`contributes.settings`, schema in `settings/schema.json`).
//!
//! Keys: `target` (`"13"` or `"14"`), `fluidNamespaces` (`prefix = Vendor\Ns1, Vendor\Ns2`),
//! `labelCalls` (names of extra ViewHelpers whose `key` argument is a label key) and
//! `conformance.enabled`. Every reader returns the neutral value when a key is absent (as in a
//! mock host with nothing set), so callers need no special case.

use openidea_plugin::host;

/// Setting `target`: the TYPO3 major to check against, `None` when unset or not `13` / `14`.
pub fn target_major() -> Option<u32> {
    let raw = host::setting("target")?;
    let major = parse_target(&raw);
    if major.is_none() {
        crate::debug::note("setting", &format!("target has the invalid value {raw}"));
    }
    major
}

/// Setting `fluidNamespaces`: `(prefix, php namespace)` pairs, one per namespace.
pub fn fluid_namespaces() -> Vec<(String, String)> {
    parse_namespaces(&string_list("fluidNamespaces"))
}

/// Setting `labelCalls`: extra ViewHelper names (`label`, `my:label` gives `label`).
pub fn label_calls() -> Vec<String> {
    string_list("labelCalls")
        .iter()
        .filter_map(|s| s.trim().rsplit(':').next().map(str::to_string))
        .filter(|s| !s.is_empty())
        .collect()
}

/// Setting `conformance.enabled`; true unless explicitly switched off.
pub fn conformance_enabled() -> bool {
    host::setting_bool("conformance.enabled").unwrap_or(true)
}

/// Setting `debug.enabled`; false unless explicitly switched on.
pub fn debug_enabled() -> bool {
    host::setting_bool("debug.enabled").unwrap_or(false)
}

fn string_list(key: &str) -> Vec<String> {
    host::setting(key)
        .and_then(|j| serde_json::from_str::<Vec<String>>(&j).ok())
        .unwrap_or_default()
}

fn parse_target(json: &str) -> Option<u32> {
    let v = json.trim().trim_matches('"');
    matches!(v, "13" | "14").then(|| v.parse().ok())?
}

/// `prefix = A\B, C\D` entries to `(prefix, php namespace)` pairs; malformed entries are dropped.
fn parse_namespaces(lines: &[String]) -> Vec<(String, String)> {
    let mut out = Vec::new();
    for line in lines {
        let Some((prefix, list)) = line.split_once('=') else {
            continue;
        };
        let prefix = prefix.trim();
        if prefix.is_empty() {
            continue;
        }
        for ns in list.split(',').map(str::trim).filter(|n| !n.is_empty()) {
            out.push((prefix.to_string(), ns.to_string()));
        }
    }
    out
}

#[cfg(test)]
mod tests {
    use super::*;
    use openidea_plugin::mock::MockHost;

    #[test]
    fn fn4_target_accepts_only_13_and_14() {
        let mock = MockHost::install();
        assert_eq!(target_major(), None);
        mock.set_setting("target", "\"14\"");
        assert_eq!(target_major(), Some(14));
        mock.set_setting("target", "\"12\"");
        assert_eq!(target_major(), None);
    }

    #[test]
    fn fn4_namespaces_split_on_commas_and_drop_malformed_lines() {
        let mock = MockHost::install();
        mock.set_setting(
            "fluidNamespaces",
            r#"["my = Acme\\A\\ViewHelpers, Acme\\B\\ViewHelpers","broken"," = X"]"#,
        );
        assert_eq!(
            fluid_namespaces(),
            [
                ("my".to_string(), "Acme\\A\\ViewHelpers".to_string()),
                ("my".to_string(), "Acme\\B\\ViewHelpers".to_string())
            ]
        );
    }

    #[test]
    fn dbg5_an_invalid_target_is_noted() {
        let mock = MockHost::install();
        mock.set_setting("debug.enabled", "true");
        mock.set_setting("target", "\"14\"");
        assert_eq!(target_major(), Some(14));
        assert!(!mock.output().contains_key("T3-Idea"));
        mock.set_setting("target", "\"12\"");
        assert_eq!(target_major(), None);
        let o = mock.output().get("T3-Idea").cloned().unwrap_or_default();
        assert!(
            o.contains("setting: target has the invalid value \"12\""),
            "{o}"
        );
    }

    #[test]
    fn dbg1_debug_is_off_unless_switched_on() {
        let mock = MockHost::install();
        assert!(!debug_enabled());
        mock.set_setting("debug.enabled", "true");
        assert!(debug_enabled());
        mock.set_setting("debug.enabled", "\"yes\"");
        assert!(!debug_enabled());
    }

    #[test]
    fn fn4_label_calls_and_conformance_defaults() {
        let mock = MockHost::install();
        assert!(label_calls().is_empty());
        assert!(conformance_enabled());
        mock.set_setting("labelCalls", r#"["my:label"," tr "]"#);
        assert_eq!(label_calls(), ["label", "tr"]);
        mock.set_setting("conformance.enabled", "false");
        assert!(!conformance_enabled());
    }
}
