//! Smoke test on real files; needs `T3_PROJECT_ROOT`. Prints counts only, never content.

use std::path::Path;

use t3idea_labels::{diff_labels, parse_lang_file_name, parse_xlf};

fn walk(dir: &Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name();
        if name == ".git" || name == "node_modules" {
            continue;
        }
        if p.is_dir() {
            walk(&p, out);
        } else if p.extension().is_some_and(|x| x == "xlf") {
            out.push(p);
        }
    }
}

#[test]
#[ignore]
fn real_xlf_files() {
    let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
        println!("T3_PROJECT_ROOT unset, skipping");
        return;
    };
    let mut files = Vec::new();
    walk(Path::new(&root), &mut files);
    let (mut parsed, mut units, mut no_body, mut no_units, mut unreadable) = (0, 0, 0, 0, 0);
    let (mut default_files, mut translations, mut pairs, mut missing, mut leftover) =
        (0, 0, 0, 0, 0);
    for p in &files {
        let Ok(text) = std::fs::read_to_string(p) else {
            unreadable += 1;
            continue;
        };
        let f = parse_xlf(&text);
        parsed += 1;
        units += f.units.len();
        if f.body_end.is_none() {
            no_body += 1;
            println!("no </body>: {}", p.display());
        }
        if f.units.is_empty() {
            no_units += 1;
            println!("no units: {}", p.display());
        }
        let name = p.file_name().unwrap().to_string_lossy();
        match parse_lang_file_name(&name) {
            Some(l) if l.lang.is_none() => default_files += 1,
            Some(l) => {
                translations += 1;
                let def = p.with_file_name(&l.default_name);
                if let Ok(dt) = std::fs::read_to_string(def) {
                    pairs += 1;
                    let d = diff_labels(&parse_xlf(&dt), &f);
                    missing += d.missing.len();
                    leftover += d.leftover.len();
                }
            }
            None => {}
        }
    }
    println!(
        "files={} parsed={parsed} unreadable={unreadable} units={units} no_body={no_body} \
         no_units={no_units} default={default_files} translations={translations} \
         pairs={pairs} missing_total={missing} leftover_total={leftover}",
        files.len()
    );
}
