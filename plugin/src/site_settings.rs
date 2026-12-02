//! TS-7: site settings as TypoScript constants (`{$my.setting}`).
//!
//! Sources: `config/sites/*/settings.yaml`, `Configuration/Sets/*/settings.yaml` (nested
//! mappings, the leaf keys joined with dots) and `Configuration/Sets/*/settings.definitions.yaml`
//! (keys under `settings:`; a key is a setting when it has a `type:` child).
//!
//! shortcut: a line based scan, not a YAML parser. Flow mappings (`{a: 1}`), multi-line scalars,
//! anchors and tabs are not understood; a list value counts as one leaf. Upgrade to a YAML crate
//! when real files show such shapes.

use std::ops::Range;

/// File name and folder globs of the files to scan, with whether they are definitions files.
pub const GLOBS: [(&str, bool); 3] = [
    ("**/config/sites/*/settings.yaml", false),
    ("**/Configuration/Sets/*/settings.yaml", false),
    ("**/Configuration/Sets/*/settings.definitions.yaml", true),
];

/// One scanned line: dotted path, byte range of its key, and its parent entry.
struct Node {
    path: String,
    key: Range<usize>,
    parent: Option<usize>,
    has_children: bool,
    has_type_child: bool,
}

/// Setting keys of one YAML text as `(dotted key, byte range of the last key segment)`.
/// `definitions` selects the `settings.definitions.yaml` shape. Never panics on odd input.
pub fn scan(src: &str, definitions: bool) -> Vec<(String, Range<usize>)> {
    let mut nodes: Vec<Node> = Vec::new();
    let mut stack: Vec<(usize, usize)> = Vec::new(); // (indent, node index)
    let mut line_start = 0;
    for line in src.split_inclusive('\n') {
        let start = line_start;
        line_start += line.len();
        let body = line.trim_end();
        let trimmed = body.trim_start();
        if trimmed.is_empty() || trimmed.starts_with(['#', '-']) {
            continue;
        }
        let indent = body.len() - trimmed.len();
        let Some(colon) = key_end(trimmed) else {
            continue;
        };
        let raw = &trimmed[..colon];
        let key = raw.trim_matches(['"', '\'']);
        if key.is_empty() {
            continue;
        }
        while stack.last().is_some_and(|&(i, _)| i >= indent) {
            stack.pop();
        }
        let parent = stack.last().map(|&(_, n)| n);
        let path = match parent {
            Some(p) => format!("{}.{key}", nodes[p].path),
            None => key.to_string(),
        };
        if let Some(p) = parent {
            nodes[p].has_children = true;
            nodes[p].has_type_child |= key == "type";
        }
        let key_start = start + indent + raw.len() - raw.trim_start_matches(['"', '\'']).len();
        nodes.push(Node {
            path,
            key: key_start..key_start + key.len(),
            parent,
            has_children: false,
            has_type_child: false,
        });
        let own = nodes.len() - 1;
        if trimmed[colon + 1..].trim().is_empty() || trimmed[colon + 1..].trim().starts_with('#') {
            stack.push((indent, own));
        }
    }
    nodes
        .iter()
        .filter_map(|n| {
            if definitions {
                let name = n.path.strip_prefix("settings.")?;
                (n.has_type_child && n.parent.is_some()).then(|| (name.to_string(), n.key.clone()))
            } else {
                (!n.has_children).then(|| (n.path.clone(), n.key.clone()))
            }
        })
        .collect()
}

/// Byte index of the `:` that ends the key of `line` (followed by a space or the end).
fn key_end(line: &str) -> Option<usize> {
    let bytes = line.as_bytes();
    (0..bytes.len())
        .find(|&i| bytes[i] == b':' && bytes.get(i + 1).is_none_or(|b| b.is_ascii_whitespace()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn keys(src: &str, definitions: bool) -> Vec<String> {
        scan(src, definitions).into_iter().map(|(k, _)| k).collect()
    }

    #[test]
    fn ts7_settings_yaml_gives_dotted_leaf_keys() {
        let src = "# site\nmy:\n  theme:\n    color: red\n    sizes:\n      - 1\n      - 2\n  flag: true\nflat.key: 'x'\n";
        assert_eq!(
            keys(src, false),
            ["my.theme.color", "my.theme.sizes", "my.flag", "flat.key"]
        );
    }

    #[test]
    fn ts7_key_range_covers_the_last_segment() {
        let src = "my:\n  theme: 1\n";
        let got = scan(src, false);
        assert_eq!(&src[got[0].1.clone()], "theme");
        let quoted = "\"a.b\": 1\n";
        assert_eq!(&quoted[scan(quoted, false)[0].1.clone()], "a.b");
    }

    #[test]
    fn ts7_definitions_name_the_keys_that_have_a_type() {
        let src = "categories:\n  my.cat:\n    label: Cat\nsettings:\n  my.setting.a:\n    type: string\n    default: x\n    label: A\n  nested:\n    deep.b:\n      type: int\n";
        assert_eq!(keys(src, true), ["my.setting.a", "nested.deep.b"]);
    }

    #[test]
    fn ts7_odd_input_never_panics_and_comments_are_ignored() {
        assert!(keys("", false).is_empty());
        assert!(keys("\t: :\n- a\n\"\": 1\nnocolon\n", false).is_empty());
        assert_eq!(keys("a: 1 # c\nb: # c\n  c: 2\n", false), ["a", "b.c"]);
    }
}
