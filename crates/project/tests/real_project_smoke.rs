//! Smoke test over a real project tree. Ignored by default; reads `T3_PROJECT_ROOT` (read-only).
//! Prints counts only, never file content.

use std::fs;
use std::path::{Path, PathBuf};
use t3idea_project::{attributes, checks, composer, extref, resolver, services};

fn walk(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(rd) = fs::read_dir(dir) else { return };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        let name = name.to_string_lossy();
        if matches!(
            name.as_ref(),
            ".git" | "vendor" | "node_modules" | "var" | "public"
        ) {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else {
            out.push(p);
        }
    }
}

#[test]
#[ignore]
fn real_project_smoke() {
    let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
        println!("T3_PROJECT_ROOT unset, skipping");
        return;
    };
    let mut files = Vec::new();
    walk(Path::new(&root), &mut files);
    let (mut comp, mut comp_ext, mut comp_fail) = (0, 0, 0);
    let (mut svc, mut svc_items, mut svc_entries, mut svc_conv) = (0, 0, 0, 0);
    let (mut refs, mut php, mut findings, mut ref_files) = (0, 0, 0, 0);
    let mut map = resolver::ExtensionMap::new();
    let mut unresolved = 0;
    for f in &files {
        let name = f.file_name().and_then(|n| n.to_str()).unwrap_or("");
        let Ok(text) = fs::read_to_string(f) else {
            continue;
        };
        if name == "composer.json" {
            comp += 1;
            match composer::parse_composer(&text) {
                Ok(i) if i.is_typo3_extension() => {
                    comp_ext += 1;
                    let dir = f.parent().and_then(Path::to_str).unwrap_or("");
                    map.add_composer(&text, dir);
                }
                Ok(_) => {}
                Err(_) => comp_fail += 1,
            }
        }
        if name == "Services.yaml" {
            svc += 1;
            let scan = services::scan_services(&text);
            svc_items += scan.items.len();
            svc_entries += scan.entries.len();
            svc_conv += attributes::conversions(&scan).len();
        }
        if name.ends_with(".php") {
            php += 1;
            findings += checks::check_php(&text, 13).len();
        }
        let r = extref::find_ext_refs(&text);
        if !r.is_empty() {
            ref_files += 1;
        }
        refs += r.len();
        for x in &r {
            if map.resolve(&text[x.range.clone()]).is_none() {
                unresolved += 1;
            }
        }
    }
    println!("files scanned: {}", files.len());
    println!("composer.json: {comp}, typo3 extensions: {comp_ext}, parse failures: {comp_fail}");
    println!("extension keys mapped: {}", map.keys().len());
    println!(
        "Services.yaml: {svc}, entries: {svc_entries}, items: {svc_items}, conversions: {svc_conv}"
    );
    println!(
        "EXT: refs: {refs} in {ref_files} files (unresolved against map, order-dependent: {unresolved})"
    );
    println!("php files: {php}, CF findings (target 13): {findings}");
}
