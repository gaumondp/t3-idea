//! t3idea-project: pure logic, no OpenIDEA API. All ranges are UTF-8 byte ranges.
//!
//! Every function takes file contents as `&str` and never touches the
//! filesystem. No function panics on any input.

pub mod attributes;
pub mod checks;
pub mod composer;
pub mod extref;
pub mod resolver;
pub mod services;

#[cfg(test)]
mod robustness {
    //! Truncated and mutated inputs must never panic.
    use super::*;

    const SEEDS: [&str; 4] = [
        "{\"name\":\"a/b\",\"type\":\"typo3-cms-extension\",\"require\":{\"typo3/cms-core\":\"^13.4 || ^14.3\"},\"autoload\":{\"psr-4\":{\"A\\\\\":[\"C/\"]}}}",
        "services:\n  _defaults:\n    autoconfigure: true\n  A\\B:\n    class: 'X'\n    exclude: ['../a', \"../é\"]\n    tags:\n      - name: event.listener\n        method: m\n      - { name: console.command, command: 'a:b' }\n    arguments: ['@x', \"@?y\"]\n    public: true\n",
        "<?php\n\ndeclare(strict_types=1);\nuse X\\ObjectManager;\n/** @inject */\n$a = $GLOBALS['TSFE'] . 'EXT:é/日' . \"it's\";\n",
        "@import 'EXT:a/b.ts' LLL:EXT:é/x.xlf:k FILE:EXT:z {EXT:q/r} é日本",
    ];

    fn exercise(s: &str) {
        let _ = composer::parse_composer(s);
        let _ = composer::majors_from_constraint(s);
        for r in extref::find_ext_refs(s) {
            assert!(s.get(r.range.clone()).is_some());
            assert!(s.get(r.ext_key.clone()).is_some());
            assert!(s.get(r.path.clone()).is_some());
        }
        let _ = extref::completion_context(s);
        let scan = services::scan_services(s);
        for i in &scan.items {
            assert!(s.get(i.range.clone()).is_some());
        }
        for c in attributes::conversions(&scan) {
            assert!(s.get(c.remove.clone()).is_some());
        }
        for f in checks::check_php(s, 13) {
            assert!(s.get(f.range.clone()).is_some());
        }
        for rel in [
            "Configuration/TCA/a.php",
            "Classes/A.php",
            "Configuration/Backend/Modules.php",
        ] {
            for f in checks::check_path(rel, s, 14) {
                assert!(s.get(f.range.clone()).is_some());
            }
        }
        let mut m = resolver::ExtensionMap::new();
        let _ = m.add_composer(s, "/r");
        let _ = m.resolve(s);
    }

    #[test]
    fn truncation_never_panics() {
        for seed in SEEDS {
            for i in 0..=seed.len() {
                if seed.is_char_boundary(i) {
                    exercise(&seed[..i]);
                    exercise(&seed[i..]);
                }
            }
        }
    }

    #[test]
    fn mutation_never_panics() {
        const JUNK: [&str; 12] = [
            "'", "\"", "{", "}", "[", "]", ":", "\n", "-", "é", "@", "\\",
        ];
        let mut state: u64 = 0x9E37_79B9_7F4A_7C15;
        let mut next = || {
            state = state
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (state >> 33) as usize
        };
        for seed in SEEDS {
            for _ in 0..300 {
                let mut s = seed.to_string();
                for _ in 0..(1 + next() % 4) {
                    let mut at = next() % (s.len() + 1);
                    while !s.is_char_boundary(at) {
                        at -= 1;
                    }
                    s.insert_str(at, JUNK[next() % JUNK.len()]);
                }
                exercise(&s);
            }
        }
    }
}
