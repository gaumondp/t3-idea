//! Minimal XLIFF 1.2 scanner and parser.

use std::ops::Range;

/// One `<trans-unit>`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Unit {
    /// Value of the `id` attribute (entities decoded).
    pub id: String,
    /// Byte range of the `id` attribute VALUE only (without quotes).
    pub id_range: Range<usize>,
    /// Text of `<source>`, entities decoded, CDATA unwrapped.
    pub source: Option<String>,
    /// Text of `<target>`, same decoding.
    pub target: Option<String>,
    /// Byte range of the whole `<trans-unit>` element.
    pub range: Range<usize>,
}

/// A parsed `.xlf` file.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct XlfFile {
    /// `source-language` of the `<file>` element.
    pub source_language: Option<String>,
    /// `target-language` of the `<file>` element.
    pub target_language: Option<String>,
    /// Byte range of the `<file ...>` start tag.
    pub file_tag_range: Option<Range<usize>>,
    /// Byte offset of `</body>`.
    pub body_end: Option<usize>,
    /// Trans-units with an `id`, in document order.
    pub units: Vec<Unit>,
}

/// Parses `text`. Never panics; malformed input yields whatever units could be read.
pub fn parse_xlf(text: &str) -> XlfFile {
    let mut f = XlfFile::default();
    let mut cur: Option<(Unit, bool)> = None; // (unit being built, has id)
    let mut pos = 0;
    while pos < text.len() {
        let (tok, next) = next_tok(text, pos);
        pos = next;
        match tok {
            Tok::Open {
                name: "file",
                attrs,
                range,
                ..
            } if f.file_tag_range.is_none() => {
                f.source_language = attr_text(text, &attrs, "source-language");
                f.target_language = attr_text(text, &attrs, "target-language");
                f.file_tag_range = Some(range);
            }
            Tok::Close {
                name: "body",
                range,
            } if f.body_end.is_none() => {
                f.body_end = Some(range.start);
            }
            Tok::Open {
                name: "trans-unit",
                attrs,
                empty,
                range,
            } => {
                finish(&mut f, cur.take(), range.start);
                let id = attrs.iter().find(|a| a.name == "id");
                let unit = Unit {
                    id: id
                        .map(|a| decode(&text[a.value.clone()]))
                        .unwrap_or_default(),
                    id_range: id.map(|a| a.value.clone()).unwrap_or(0..0),
                    source: None,
                    target: None,
                    range: range.clone(),
                };
                if empty {
                    finish(&mut f, Some((unit, id.is_some())), range.end);
                } else {
                    cur = Some((unit, id.is_some()));
                }
            }
            Tok::Close {
                name: "trans-unit",
                range,
            } => {
                finish(&mut f, cur.take(), range.end);
            }
            Tok::Open {
                name: name @ ("source" | "target"),
                empty: false,
                ..
            } => {
                if let Some((u, _)) = cur.as_mut() {
                    let (s, end) = element_text(text, pos, name);
                    pos = end;
                    let slot = if name == "source" {
                        &mut u.source
                    } else {
                        &mut u.target
                    };
                    slot.get_or_insert(s);
                }
            }
            _ => {}
        }
    }
    finish(&mut f, cur.take(), text.len());
    f
}

/// Ends the unit at `end` and pushes it (only if it has an `id`).
fn finish(f: &mut XlfFile, cur: Option<(Unit, bool)>, end: usize) {
    if let Some((mut u, has_id)) = cur {
        u.range.end = end;
        if has_id {
            f.units.push(u);
        }
    }
}

fn attr_text(text: &str, attrs: &[Attr], name: &str) -> Option<String> {
    attrs
        .iter()
        .find(|a| a.name == name)
        .map(|a| decode(&text[a.value.clone()]))
}

/// Collects the text of an element whose start tag ended at `pos`; returns text and the
/// offset after the closing tag (or end of input).
fn element_text(text: &str, mut pos: usize, name: &str) -> (String, usize) {
    let mut out = String::new();
    while pos < text.len() {
        let (tok, next) = next_tok(text, pos);
        pos = next;
        match tok {
            Tok::Close { name: n, .. } if n == name => break,
            Tok::Text(r) => out.push_str(&decode(&text[r])),
            Tok::CData(r) => out.push_str(&text[r]),
            _ => {}
        }
    }
    (out, pos)
}

/// Decodes the five predefined entities and numeric references; unknown ones stay as written.
fn decode(raw: &str) -> String {
    let mut out = String::with_capacity(raw.len());
    let mut rest = raw;
    while let Some(i) = rest.find('&') {
        out.push_str(&rest[..i]);
        rest = &rest[i..];
        let decoded = rest.find(';').filter(|&e| e <= 10).and_then(|e| {
            let ch = match &rest[1..e] {
                "amp" => '&',
                "lt" => '<',
                "gt" => '>',
                "quot" => '"',
                "apos" => '\'',
                n => {
                    let n = n.strip_prefix('#')?;
                    let code = match n.strip_prefix(['x', 'X']) {
                        Some(h) => u32::from_str_radix(h, 16).ok()?,
                        None => n.parse().ok()?,
                    };
                    char::from_u32(code)?
                }
            };
            Some((ch, e + 1))
        });
        match decoded {
            Some((ch, len)) => {
                out.push(ch);
                rest = &rest[len..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

struct Attr<'a> {
    name: &'a str,
    value: Range<usize>,
}

enum Tok<'a> {
    Open {
        name: &'a str,
        attrs: Vec<Attr<'a>>,
        empty: bool,
        range: Range<usize>,
    },
    Close {
        name: &'a str,
        range: Range<usize>,
    },
    Text(Range<usize>),
    CData(Range<usize>),
    Other,
}

/// Finds `pat` at or after `from`; returns (start of match, offset after it), or end of input.
fn find_from(s: &str, from: usize, pat: &str) -> (usize, usize) {
    match s[from..].find(pat) {
        Some(i) => (from + i, from + i + pat.len()),
        None => (s.len(), s.len()),
    }
}

/// Scans one token starting at `pos` (`pos < s.len()`); always advances.
/// shortcut: no DTD internal subset, no namespace handling; `>` inside a quoted attribute is ok.
fn next_tok(s: &str, pos: usize) -> (Tok<'_>, usize) {
    let b = s.as_bytes();
    if b[pos] != b'<' {
        let end = s[pos..].find('<').map_or(s.len(), |i| pos + i);
        return (Tok::Text(pos..end), end);
    }
    let rest = &s[pos..];
    if rest.starts_with("<!--") {
        return (Tok::Other, find_from(s, pos + 4, "-->").1);
    }
    if rest.starts_with("<![CDATA[") {
        let (end, next) = find_from(s, pos + 9, "]]>");
        return (Tok::CData(pos + 9..end), next);
    }
    if rest.starts_with("<?") {
        return (Tok::Other, find_from(s, pos + 2, "?>").1);
    }
    if rest.starts_with("<!") {
        return (Tok::Other, find_from(s, pos + 2, ">").1);
    }
    let closing = b.get(pos + 1) == Some(&b'/');
    let mut i = pos + if closing { 2 } else { 1 };
    let is_end = |c: u8| c.is_ascii_whitespace() || c == b'/' || c == b'>';
    let name_start = i;
    while i < b.len() && !is_end(b[i]) {
        i += 1;
    }
    let name = &s[name_start..i];
    let (mut attrs, mut empty) = (Vec::new(), false);
    while i < b.len() && b[i] != b'>' {
        if b[i].is_ascii_whitespace() {
            i += 1;
        } else if b[i] == b'/' {
            empty = b.get(i + 1) == Some(&b'>');
            i += 1;
        } else {
            let n0 = i;
            while i < b.len() && !is_end(b[i]) && b[i] != b'=' {
                i += 1;
            }
            let aname = &s[n0..i];
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            if b.get(i) != Some(&b'=') {
                i = i.max(n0 + 1);
                continue;
            }
            i += 1;
            while i < b.len() && b[i].is_ascii_whitespace() {
                i += 1;
            }
            let value = match b.get(i) {
                Some(&q) if q == b'"' || q == b'\'' => {
                    let v0 = i + 1;
                    let v1 = s[v0..].find(q as char).map_or(s.len(), |k| v0 + k);
                    i = (v1 + 1).min(s.len());
                    v0..v1
                }
                _ => {
                    let v0 = i;
                    while i < b.len() && !b[i].is_ascii_whitespace() && b[i] != b'>' {
                        i += 1;
                    }
                    v0..i
                }
            };
            attrs.push(Attr { name: aname, value });
        }
    }
    let end = (i + 1).min(s.len());
    let range = pos..end;
    if closing {
        (Tok::Close { name, range }, end)
    } else {
        (
            Tok::Open {
                name,
                attrs,
                empty,
                range,
            },
            end,
        )
    }
}

/// Kind of a language file, from its name.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct LangFile {
    /// Language code (`de`, `fr`, `de_AT`), `None` for the default language file.
    pub lang: Option<String>,
    /// Name of the default-language file this one belongs to (`locallang.xlf`).
    pub default_name: String,
}

/// Classifies a file name or path: `locallang.xlf` is default, `de.locallang.xlf` a translation.
/// Returns `None` if it is not an `.xlf` file.
pub fn parse_lang_file_name(path: &str) -> Option<LangFile> {
    let name = path.rsplit('/').next().unwrap_or(path);
    let stem = name.strip_suffix(".xlf")?;
    if let Some((lang, base)) = stem.split_once('.') {
        let mut parts = lang.split(['_', '-']);
        let primary = parts.next().unwrap_or("");
        let is_lang = (2..=3).contains(&primary.len())
            && primary.bytes().all(|c| c.is_ascii_lowercase())
            && parts.all(|p| !p.is_empty() && p.bytes().all(|c| c.is_ascii_alphanumeric()));
        if is_lang && !base.is_empty() {
            return Some(LangFile {
                lang: Some(lang.to_string()),
                default_name: format!("{base}.xlf"),
            });
        }
    }
    Some(LangFile {
        lang: None,
        default_name: name.to_string(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const SAMPLE: &str = "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<xliff version=\"1.2\">\n\t<file source-language=\"en\" target-language='de' datatype=\"plaintext\">\n\t\t<body>\n\t\t\t<trans-unit resname=\"a\" id=\"a.b\">\n\t\t\t\t<source>Hello &amp; <![CDATA[<b>x</b>]]></source>\n\t\t\t\t<target>Hallo</target>\n\t\t\t</trans-unit>\n\t\t\t<trans-unit id='c' />\n\t\t\t<!-- <trans-unit id=\"no\"> -->\n\t\t</body>\n\t</file>\n</xliff>\n";

    #[test]
    fn lb1_parse_units() {
        let f = parse_xlf(SAMPLE);
        assert_eq!(f.source_language.as_deref(), Some("en"));
        assert_eq!(f.target_language.as_deref(), Some("de"));
        assert_eq!(f.units.len(), 2);
        let u = &f.units[0];
        assert_eq!(u.id, "a.b");
        assert_eq!(&SAMPLE[u.id_range.clone()], "a.b");
        assert_eq!(u.source.as_deref(), Some("Hello & <b>x</b>"));
        assert_eq!(u.target.as_deref(), Some("Hallo"));
        assert!(SAMPLE[u.range.clone()].starts_with("<trans-unit resname"));
        assert!(SAMPLE[u.range.clone()].ends_with("</trans-unit>"));
        let u = &f.units[1];
        assert_eq!(&SAMPLE[u.id_range.clone()], "c");
        assert_eq!(&SAMPLE[u.range.clone()], "<trans-unit id='c' />");
        assert_eq!(&SAMPLE[f.body_end.unwrap()..][..7], "</body>");
        assert!(SAMPLE[f.file_tag_range.clone().unwrap()].starts_with("<file "));
    }

    #[test]
    fn lb1_entities_in_id_and_numeric() {
        let f = parse_xlf(
            "<body><trans-unit id=\"a&amp;b\"><source>&#65;&#x42;&lt;&bogus;</source></trans-unit></body>",
        );
        assert_eq!(f.units[0].id, "a&b");
        assert_eq!(f.units[0].source.as_deref(), Some("AB<&bogus;"));
    }

    #[test]
    fn lb1_unit_without_id_skipped_and_unclosed_kept() {
        let f =
            parse_xlf("<trans-unit><source>x</source></trans-unit><trans-unit id=\"k\"><source>y");
        assert_eq!(f.units.len(), 1);
        assert_eq!(f.units[0].id, "k");
    }

    #[test]
    fn lb1_never_panics_on_truncated_and_mutated() {
        let mut seed: u64 = 12345;
        let mut next = || {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            (seed >> 33) as usize
        };
        for cut in 0..SAMPLE.len() {
            if SAMPLE.is_char_boundary(cut) {
                parse_xlf(&SAMPLE[..cut]);
            }
        }
        let junk = [
            "<",
            ">",
            "\"",
            "'",
            "=",
            "/",
            "&",
            "<![CDATA[",
            "]]>",
            "<!--",
            "é",
            "\u{1F600}",
        ];
        for _ in 0..3000 {
            let mut b = SAMPLE.to_string();
            for _ in 0..1 + next() % 4 {
                let mut p = next() % (b.len() + 1);
                while !b.is_char_boundary(p) {
                    p -= 1;
                }
                if next() % 2 == 0 {
                    b.insert_str(p, junk[next() % junk.len()]);
                } else if p < b.len() {
                    let e = (p + 1..=b.len()).find(|&e| b.is_char_boundary(e)).unwrap();
                    b.replace_range(p..e, "");
                }
            }
            let f = parse_xlf(&b);
            for u in &f.units {
                assert!(b.get(u.id_range.clone()).is_some() && b.get(u.range.clone()).is_some());
            }
        }
    }

    #[test]
    fn lb1_fast_on_5000_units() {
        let mut s = String::from("<xliff><file source-language=\"en\"><body>\n");
        for i in 0..5000 {
            s.push_str(&format!(
                "\t<trans-unit id=\"k.{i}\"><source>Text {i}</source></trans-unit>\n"
            ));
        }
        s.push_str("</body></file></xliff>");
        let t = std::time::Instant::now();
        let f = parse_xlf(&s);
        assert_eq!(f.units.len(), 5000);
        assert!(t.elapsed().as_millis() < 1000, "{:?}", t.elapsed());
    }

    #[test]
    fn lb3_lang_file_names() {
        let d = parse_lang_file_name("locallang.xlf").unwrap();
        assert_eq!((d.lang, d.default_name.as_str()), (None, "locallang.xlf"));
        let d = parse_lang_file_name("a/b/de.locallang.xlf").unwrap();
        assert_eq!(
            (d.lang.as_deref(), d.default_name.as_str()),
            (Some("de"), "locallang.xlf")
        );
        let d = parse_lang_file_name("fr_CA.locallang_db.xlf").unwrap();
        assert_eq!(
            (d.lang.as_deref(), d.default_name.as_str()),
            (Some("fr_CA"), "locallang_db.xlf")
        );
        let d = parse_lang_file_name("locallang_db.xlf").unwrap();
        assert_eq!(d.lang, None);
        assert!(parse_lang_file_name("locallang.xml").is_none());
        assert!(parse_lang_file_name("de.xlf").unwrap().lang.is_none());
    }
}
