//! Robustness, speed and optional real-file smoke tests.

use std::time::Instant;
use t3idea_fluid::*;

const SAMPLE: &str = r#"<html xmlns:x="http://typo3.org/ns/Vendor/Ext/ViewHelpers" data-namespace-typo3-fluid="true">
{namespace y=A\B\ViewHelpers}
<f:layout name="Default"/>
<f:section name="Main">
  <f:for each="{items}" as="item" iteration="it">
    <a href="{f:uri.page(pageUid: item.uid, additionalParams: {a: 'it\'s', b: 2})}" class="{f:if(condition: '{it.isFirst}', then: 'first')}">
      {item.title -> f:format.html()} {{ vue }} ${js}
    </a>
    <f:render partial="Foo/Bar" section="S" arguments="{item: item}"/>
  </f:for>
  <!-- comment éà -->
  <script>var o = {a: 1};</script><style>a{b:c}</style>
</f:section>
</html>
"#;

fn exercise(text: &str) {
    let ns = Namespaces::resolve(text, &[("z", "Z\\VH")]);
    let _ = scan_inline(text);
    for u in find_viewhelpers(text) {
        let _ = u.class_candidates(&ns);
    }
    let _ = find_references(text, &ns);
    let _ = find_sections(text, &ns);
    for off in (0..=text.len() + 2).step_by((text.len() / 400).max(1)) {
        let _ = variables_at(text, off, &ns);
        let _ = inline_to_tag(text, off);
        let _ = tag_to_inline(text, off);
        let _ = comment_to_fluid(text, off, &ns);
    }
}

fn boundaries(text: &str) -> Vec<usize> {
    (0..=text.len())
        .filter(|i| text.is_char_boundary(*i))
        .collect()
}

#[test]
fn never_panics_on_truncated_input() {
    for end in boundaries(SAMPLE) {
        exercise(&SAMPLE[..end]);
    }
    for start in boundaries(SAMPLE) {
        exercise(&SAMPLE[start..]);
    }
}

#[test]
fn never_panics_on_mutated_input() {
    let junk = [
        '{', '}', '(', ')', '<', '>', '"', '\'', '\\', ':', '-', '$', '/', 'é', ' ',
    ];
    let chars: Vec<char> = SAMPLE.chars().collect();
    let mut seed: u64 = 0x2545_F491_4F6C_DD1D;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    for _ in 0..150 {
        let mut c = chars.clone();
        for _ in 0..(1 + next() % 6) {
            let i = (next() % c.len() as u64) as usize;
            let j = (next() % junk.len() as u64) as usize;
            if next() % 3 == 0 {
                c.remove(i);
            } else {
                c[i] = junk[j];
            }
        }
        let text: String = c.into_iter().collect();
        exercise(&text);
    }
}

#[test]
fn never_panics_on_pathological_input() {
    for t in [
        "{",
        "{{",
        "${",
        "<",
        "<f:",
        "<f:a b=",
        "<f:a b=\"",
        "{f:a(",
        "'",
        "\\",
        "{a.",
        "<!--",
        "{namespace",
        "xmlns:",
    ] {
        exercise(t);
    }
    exercise(&"{a ".repeat(300));
    exercise(&"<f:a \"".repeat(300));
}

#[test]
fn fast_on_2000_line_template() {
    let text = SAMPLE.repeat(2000 / SAMPLE.lines().count() + 1);
    assert!(text.lines().count() >= 2000);
    let start = Instant::now();
    let ns = Namespaces::resolve(&text, &[]);
    let _ = scan_inline(&text);
    let _ = find_viewhelpers(&text);
    let _ = find_references(&text, &ns);
    let _ = find_sections(&text, &ns);
    let _ = variables_at(&text, text.len() / 2, &ns);
    let _ = inline_to_tag(&text, text.len() / 2);
    let _ = tag_to_inline(&text, text.len() / 2);
    let elapsed = start.elapsed();
    assert!(elapsed.as_millis() < 1000, "too slow: {elapsed:?}");
}

fn collect(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !matches!(name.as_str(), ".git" | "node_modules" | "vendor") {
                collect(&p, out);
            }
        } else if name.ends_with(".html") && p.to_string_lossy().contains("/Resources/Private/") {
            out.push(p);
        }
    }
}

/// Real-file smoke test. Prints counts only, never file content.
#[test]
#[ignore]
fn smoke_real_templates() {
    let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
        println!("T3_PROJECT_ROOT unset, skipping");
        return;
    };
    let mut files = Vec::new();
    collect(std::path::Path::new(&root), &mut files);
    let (mut parsed, mut tokens, mut usages, mut unresolved, mut refs, mut sections) =
        (0, 0, 0, 0, 0, 0);
    let mut unresolved_files = 0;
    let mut declared_but_unresolved = 0;
    let mut slowest = std::time::Duration::ZERO;
    let mut unknown: std::collections::BTreeMap<String, usize> = Default::default();
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        let t0 = Instant::now();
        let ns = Namespaces::resolve(&text, &[]);
        parsed += 1;
        tokens += scan_inline(&text).len();
        let us = find_viewhelpers(&text);
        usages += us.len();
        let bad = us.iter().filter(|u| ns.get(&u.prefix).is_empty()).count();
        unresolved += bad;
        for u in us.iter().filter(|u| ns.get(&u.prefix).is_empty()) {
            *unknown.entry(u.prefix.clone()).or_default() += 1;
            let pf = &u.prefix;
            if text.contains(&format!("xmlns:{pf}="))
                || text.contains(&format!("{{namespace {pf}="))
                || text.contains(&format!("{{namespace {pf} "))
            {
                declared_but_unresolved += 1;
            }
        }
        unresolved_files += usize::from(bad > 0);
        refs += find_references(&text, &ns).len();
        sections += find_sections(&text, &ns).len();
        slowest = slowest.max(t0.elapsed());
    }
    println!("unresolved prefixes: {unknown:?} declared_but_unresolved={declared_but_unresolved}");
    println!(
        "files={} parsed={parsed} tokens={tokens} usages={usages} unresolved_prefix_usages={unresolved} files_with_unresolved={unresolved_files} refs={refs} sections={sections} slowest={slowest:?}",
        files.len()
    );
}
