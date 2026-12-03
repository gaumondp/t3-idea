use t3idea_typoscript::*;

const S: SourceKind = SourceKind::Setup;

fn slice<'a>(t: &'a str, r: &std::ops::Range<usize>) -> &'a str {
    &t[r.clone()]
}

fn kinds(text: &str) -> Vec<(TokenKind, String)> {
    parse(text, S)
        .tokens
        .iter()
        .map(|t| (t.kind, slice(text, &t.range).to_string()))
        .collect()
}

// ---------- TS-2 tokens ----------

#[test]
fn ts2_token_comment_operator_path_value() {
    let k = kinds("# hi\n// there\npage.title = Hello\n");
    assert_eq!(k[0], (TokenKind::Comment, "# hi".into()));
    assert_eq!(k[1], (TokenKind::Comment, "// there".into()));
    assert_eq!(k[2], (TokenKind::PropertyPath, "page.title".into()));
    assert_eq!(k[3], (TokenKind::Operator, "=".into()));
    assert_eq!(k[4], (TokenKind::Value, "Hello".into()));
}

#[test]
fn ts2_token_operators() {
    for (src, op) in [
        ("a =< b.c", "=<"),
        ("a < b.c", "<"),
        ("a > ", ">"),
        ("a := appendString(x)", ":="),
        ("a <= b", "<="),
    ] {
        let k = kinds(src);
        assert!(
            k.contains(&(TokenKind::Operator, op.into())),
            "{src}: {k:?}"
        );
    }
}

#[test]
fn ts2_token_constant_and_object_type() {
    let k = kinds("a = TEXT\nb = x{$p.q}y\n");
    assert!(k.contains(&(TokenKind::ObjectType, "TEXT".into())));
    assert!(k.contains(&(TokenKind::ConstantRef, "{$p.q}".into())));
}

#[test]
fn ts2_token_condition_import_and_block_comment() {
    let k =
        kinds("[request.getPage().uid == 1]\n@import 'EXT:a/b.typoscript'\n/* x\ny */\n[END]\n");
    assert_eq!(k[0].0, TokenKind::Condition);
    assert_eq!(
        k[1],
        (TokenKind::Import, "@import 'EXT:a/b.typoscript'".into())
    );
    assert_eq!(k[2], (TokenKind::Comment, "/* x\ny */".into()));
    assert_eq!(k[3], (TokenKind::Condition, "[END]".into()));
    assert!(parse("a = b", S).tokens.iter().all(|t| !t.known));
}

// ---------- TS-3 folds and outline ----------

#[test]
fn ts3_folds() {
    let t = "a {\n  b = 1\n}\nc (\n x\n)\n/* c\n d */\n[X]\ne = 1\n[END]\n";
    let p = parse(t, S);
    let f = |k: FoldKind| -> Vec<&str> {
        p.folds
            .iter()
            .filter(|f| f.kind == k)
            .map(|f| slice(t, &f.range))
            .collect()
    };
    assert_eq!(f(FoldKind::Block), vec!["a {\n  b = 1\n}"]);
    assert_eq!(f(FoldKind::MultiLine), vec!["c (\n x\n)"]);
    assert_eq!(f(FoldKind::Comment), vec!["/* c\n d */"]);
    assert_eq!(f(FoldKind::Condition), vec!["[X]\ne = 1"]);
}

#[test]
fn ts3_symbols_nested() {
    let t = "lib.menu {\n  main {\n    x = 1\n  }\n}\n";
    let p = parse(t, S);
    let s: Vec<_> = p
        .symbols
        .iter()
        .map(|s| (s.path.as_str(), s.name.as_str(), s.depth))
        .collect();
    assert_eq!(
        s,
        vec![("lib.menu", "lib.menu", 0), ("lib.menu.main", "main", 1)]
    );
    assert_eq!(slice(t, &p.symbols[1].name_range), "main");
    assert!(slice(t, &p.symbols[1].range).starts_with("main {"));
}

// ---------- TS-4 formatter ----------

#[test]
fn ts4_format_indents_nested_blocks() {
    let src = "a {\nb {\n\t c = 1\n}\n    }\n# x\n";
    assert_eq!(format(src), "a {\n  b {\n    c = 1\n  }\n}\n# x\n");
}

#[test]
fn ts4_format_idempotent_and_minimal() {
    let ok = "a {\n  b = 1\n}\n";
    assert!(format_edits(ok).is_empty());
    let src = "a {\nb (\n   keep\n)\n}\n";
    let once = format(src);
    assert_eq!(once, "a {\n  b (\n   keep\n)\n}\n");
    assert_eq!(format(&once), once);
}

// ---------- TS-9 cursor ----------

#[test]
fn ts9_path_segment() {
    let t = "lib.menu {\n  main.x = 1\n}\n";
    let off = t.find("main").unwrap() + 1;
    match at_offset(t, off, S) {
        Some(Target::Path { segment, path }) => {
            assert_eq!(slice(t, &segment), "main");
            assert_eq!(path, "lib.menu.main");
        }
        o => panic!("{o:?}"),
    }
    let off = t.find(".x").unwrap() + 2;
    match at_offset(t, off, S) {
        Some(Target::Path { path, .. }) => assert_eq!(path, "lib.menu.main.x"),
        o => panic!("{o:?}"),
    }
}

#[test]
fn ts9_copy_source_path() {
    let t = "a.b < lib.menu.main\n";
    let off = t.find("menu").unwrap();
    match at_offset(t, off, S) {
        Some(Target::Path { path, .. }) => assert_eq!(path, "lib.menu"),
        o => panic!("{o:?}"),
    }
}

#[test]
fn ts9_constant_import_ext() {
    let t = "a = {$x.y}\n@import 'EXT:foo/*.typoscript'\nb = EXT:bar/Res/f.html here\n";
    let c = at_offset(t, t.find("x.y").unwrap(), S);
    assert_eq!(
        c,
        Some(Target::Constant {
            name: "x.y".into(),
            range: 4..10
        })
    );
    match at_offset(t, t.find("foo").unwrap(), S) {
        Some(Target::ImportTarget { text, .. }) => assert_eq!(text, "EXT:foo/*.typoscript"),
        o => panic!("{o:?}"),
    }
    match at_offset(t, t.find("bar").unwrap(), S) {
        Some(Target::ExtPath { text, .. }) => assert_eq!(text, "EXT:bar/Res/f.html"),
        o => panic!("{o:?}"),
    }
    assert_eq!(at_offset(t, 10_000, S), None);
}

// ---------- TS-11 diagnostics ----------

fn codes(t: &str) -> Vec<&'static str> {
    parse(t, S).diagnostics.iter().map(|d| d.code).collect()
}

#[test]
fn ts11_unclosed_block() {
    let t = "a {\n  b = 1\n";
    let p = parse(t, S);
    assert_eq!(codes(t), vec!["TS001"]);
    assert_eq!(slice(t, &p.diagnostics[0].range), "a");
    assert_eq!(p.diagnostics[0].severity, Severity::Error);
}

#[test]
fn ts11_stray_brace() {
    let t = "a = 1\n}\n";
    let p = parse(t, S);
    assert_eq!(codes(t), vec!["TS002"]);
    assert_eq!(slice(t, &p.diagnostics[0].range), "}");
}

#[test]
fn ts11_missing_operator() {
    assert_eq!(codes("page.title Hello\n"), vec!["TS003"]);
    assert_eq!(codes("page.title\n"), vec!["TS003"]);
}

#[test]
fn ts11_comment_end_without_a_start() {
    // A block comment closed twice: the second `*/` is not a property path.
    assert_eq!(codes("/* a */\nb = 1\n  */\n"), vec!["TS007"]);
    let p = parse("*/\n", S);
    assert_eq!(p.diagnostics[0].severity, Severity::Warning);
}

#[test]
fn ts11_unterminated_multiline_and_comment() {
    assert_eq!(codes("a (\n x\n"), vec!["TS004"]);
    assert_eq!(codes("/* x\n"), vec!["TS006"]);
}

#[test]
fn ts11_import_without_target_and_clean() {
    assert_eq!(codes("@import\n"), vec!["TS005"]);
    assert!(codes("a {\n b = 1\n}\n@import 'EXT:a/b.typoscript'\n[X]\n[END]\n").is_empty());
}

// ---------- TS-12 quick fix ----------

#[test]
fn ts12_convert_include() {
    assert_eq!(
        convert_include(r#"<INCLUDE_TYPOSCRIPT: source="FILE:EXT:a/Config/b.typoscript">"#),
        Ok("@import 'EXT:a/Config/b.typoscript'".to_string())
    );
    assert_eq!(
        convert_include(r#"<INCLUDE_TYPOSCRIPT: source="FILE:EXT:a/Configuration/page.tsconfig">"#),
        Ok("@import 'EXT:a/Configuration/page.tsconfig'".to_string())
    );
    assert_eq!(
        convert_include(
            r#"<INCLUDE_TYPOSCRIPT: source="FILE:EXT:a/b.typoscript" condition="[x]">"#
        ),
        Err(ConvertError::ConditionNotConvertible)
    );
    assert_eq!(
        convert_include("<INCLUDE_TYPOSCRIPT: >"),
        Err(ConvertError::NoSource)
    );
}

/// Review of PR l0ng-ai/openidea-plugins#448, after the TYPO3 13.4 migration guide
/// (Deprecation-105171): `@import` loads only `EXT:` files ending in `.typoscript` or
/// `.tsconfig`, and no folder recursively. Anything else needs a file moved or renamed first,
/// so the action is not offered.
#[test]
fn ts12_includes_that_need_a_file_moved_or_renamed_are_not_converted() {
    for source in [
        "FILE:EXT:e/Configuration/TypoScript/setup.txt",
        "FILE:EXT:e/Configuration/TypoScript/setup.ts",
        "FILE:./fileadmin/templates/setup.typoscript",
        "FILE:fileadmin/templates/setup.typoscript",
        // The legacy DIR include is recursive and honours `extensions=`; `@import` is neither.
        "DIR:EXT:e/Configuration/TypoScript/",
    ] {
        let line = format!(r#"<INCLUDE_TYPOSCRIPT: source="{source}">"#);
        assert_eq!(
            convert_include(&line),
            Err(ConvertError::NeedsFileChanges),
            "{source}"
        );
    }
}

#[test]
fn ts12_include_is_indexed_as_deprecated_import() {
    let t = "<INCLUDE_TYPOSCRIPT: source=\"FILE:EXT:a/b.ts\">\n";
    let p = parse(t, S);
    assert_eq!(p.imports.len(), 1);
    assert!(p.imports[0].deprecated);
    assert_eq!(p.imports[0].target, "FILE:EXT:a/b.ts");
}

// ---------- index (FN-2 / TS-6) ----------

#[test]
fn index_entries_full_paths_and_ranges() {
    let t = "lib.menu {\n  main = HMENU\n}\nx.y = hello world\n";
    let e = entries(t, SourceKind::Constants);
    assert_eq!(e.len(), 2);
    assert_eq!(e[0].path, "lib.menu.main");
    assert_eq!(e[0].operator, Operator::Assign);
    assert_eq!(e[0].value, "HMENU");
    assert_eq!(slice(t, &e[0].path_range), "main");
    assert_eq!(slice(t, &e[0].value_range), "HMENU");
    assert_eq!(e[0].kind, SourceKind::Constants);
    assert_eq!(e[1].path, "x.y");
    assert_eq!(e[1].value, "hello world");
}

#[test]
fn index_copy_reference_unset_modify_multiline() {
    let t = "a.b < lib.c\nd =< lib.e\nf >\ng := appendString(x)\nh (\n l1\n l2\n)\n";
    let e = entries(t, S);
    assert_eq!(e[0].operator, Operator::Copy);
    assert_eq!(e[0].source.as_deref(), Some("lib.c"));
    assert_eq!(e[1].operator, Operator::Reference);
    assert_eq!(e[1].source.as_deref(), Some("lib.e"));
    assert_eq!(e[2].operator, Operator::Unset);
    assert_eq!(e[3].operator, Operator::Modify);
    assert_eq!(e[3].value, "appendString(x)");
    assert_eq!(e[4].operator, Operator::MultiLine);
    assert_eq!(e[4].value, " l1\n l2");
    assert_eq!(slice(t, &e[4].value_range), " l1\n l2");
}

#[test]
fn index_relative_copy_in_block() {
    let e = entries("a.b {\n  c < .d\n}\n", S);
    assert_eq!(e[0].path, "a.b.c");
    assert_eq!(e[0].source.as_deref(), Some("a.b.d"));
}

#[test]
fn index_crlf_and_unicode() {
    let t = "a {\r\n  é = ü\r\n}\r\n";
    let e = entries(t, S);
    assert_eq!(e[0].path, "a.é");
    assert_eq!(e[0].value, "ü");
}

// ---------- robustness ----------

const SAMPLE: &str = "# c\nlib.menu {\n  main = HMENU\n  x (\n   a\n  )\n}\n[A]\n@import 'EXT:a/*.typoscript'\n/* z */\n<INCLUDE_TYPOSCRIPT: source=\"FILE:EXT:a/b.ts\">\na =< b\nc := f(é)\n[END]\n";

#[test]
fn fuzz_truncated_and_mutated_never_panic() {
    let mut seed: u64 = 0x9E3779B97F4A7C15;
    let mut next = || {
        seed ^= seed << 13;
        seed ^= seed >> 7;
        seed ^= seed << 17;
        seed
    };
    let bytes = SAMPLE.as_bytes();
    for cut in 0..=bytes.len() {
        let s = String::from_utf8_lossy(&bytes[..cut]).into_owned();
        exercise(&s);
    }
    let alphabet = b"{}()[]=<>:#/*@'\"$ \n\t.\xc3\xa9\xff";
    for _ in 0..2000 {
        let mut b = bytes.to_vec();
        for _ in 0..(next() % 6 + 1) {
            let i = (next() as usize) % b.len();
            b[i] = alphabet[(next() as usize) % alphabet.len()];
        }
        exercise(&String::from_utf8_lossy(&b));
    }
    for _ in 0..300 {
        let n = (next() % 200) as usize;
        let b: Vec<u8> = (0..n)
            .map(|_| alphabet[(next() as usize) % alphabet.len()])
            .collect();
        exercise(&String::from_utf8_lossy(&b));
    }
}

fn exercise(s: &str) {
    let p = parse(s, S);
    for t in &p.tokens {
        assert!(
            t.range.end <= s.len()
                && s.is_char_boundary(t.range.start)
                && s.is_char_boundary(t.range.end)
        );
    }
    let f = format(s);
    assert_eq!(format(&f), f, "idempotent for {s:?}");
    for i in 0..=s.len() + 1 {
        let _ = at_offset(s, i, S);
    }
    let _ = convert_include(s);
}

#[test]
fn perf_5000_lines() {
    let mut t = String::new();
    for i in 0..1000 {
        t.push_str(&format!(
            "# c{i}\nlib.m{i} {{\n  a = TEXT\n  a.value = {{$x.y}}\n}}\n"
        ));
    }
    let start = std::time::Instant::now();
    let p = parse(&t, S);
    let el = start.elapsed();
    assert_eq!(p.entries.len(), 2000);
    // Generous bound for debug builds; release is far below 20 ms.
    assert!(el.as_millis() < 200, "{el:?}");
}

fn walk(dir: &std::path::Path, out: &mut Vec<std::path::PathBuf>) {
    let Ok(rd) = std::fs::read_dir(dir) else {
        return;
    };
    for e in rd.flatten() {
        let p = e.path();
        let name = e.file_name().to_string_lossy().into_owned();
        if p.is_dir() {
            if !matches!(name.as_str(), ".git" | "node_modules" | "vendor" | "var") {
                walk(&p, out);
            }
        } else if name.ends_with(".typoscript") || name.ends_with(".tsconfig") {
            out.push(p);
        }
    }
}

/// Smoke test on a real project. Prints counts and file paths only.
#[test]
#[ignore]
fn smoke_real_files() {
    let Ok(root) = std::env::var("T3_PROJECT_ROOT") else {
        println!("T3_PROJECT_ROOT unset, skipped");
        return;
    };
    let mut files = Vec::new();
    walk(std::path::Path::new(&root), &mut files);
    let (mut entries, mut imports, mut diags, mut bad, mut lines) = (0, 0, 0, 0, 0);
    let mut slowest = std::time::Duration::ZERO;
    for f in &files {
        let Ok(text) = std::fs::read_to_string(f) else {
            continue;
        };
        lines += text.lines().count();
        let kind = if f.extension().is_some_and(|e| e == "tsconfig") {
            SourceKind::TsConfig
        } else {
            SourceKind::Setup
        };
        let t = std::time::Instant::now();
        let p = parse(&text, kind);
        slowest = slowest.max(t.elapsed());
        entries += p.entries.len();
        imports += p.imports.len();
        diags += p.diagnostics.len();
        if !p.diagnostics.is_empty() {
            bad += 1;
            let d = &p.diagnostics[0];
            println!("DIAG {} {} at byte {}", f.display(), d.code, d.range.start);
        }
        assert_eq!(format(&format(&text)), format(&text));
    }
    println!(
        "files={} lines={lines} entries={entries} imports={imports} diagnostics={diags} files_with_diag={bad} slowest={slowest:?}",
        files.len()
    );
}
