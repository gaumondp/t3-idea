use std::ops::Range;

/// Kind of a token produced by [`scan_inline`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum TokenKind {
    /// `{` or `}`.
    Brace,
    /// `(` or `)`.
    Paren,
    /// First segment of a variable path.
    Variable,
    /// Later segment of a variable path (`b` in `a.b`).
    Property,
    /// `prefix:name.sub` of a ViewHelper call (followed by `(`).
    ViewHelper,
    /// Argument or array key followed by `:`.
    ArgumentName,
    /// Quoted string, quotes included.
    String,
    /// Number literal.
    Number,
    /// Operator such as `==`, `+`, `?`.
    Operator,
    /// The `->` pipe.
    Pipe,
}

/// A token and its UTF-8 byte range.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Token {
    /// Token kind.
    pub kind: TokenKind,
    /// Byte range in the scanned text.
    pub range: Range<usize>,
}

/// One `{...}` expression: its byte range (braces included) and tokens.
pub(crate) struct Expr {
    pub range: Range<usize>,
    pub tokens: Vec<Token>,
}

/// Longest expression we try to match.
/// shortcut: expressions longer than this are not scanned, raise if real templates need it.
const MAX_EXPR: usize = 8 * 1024;

/// Scan the inline expressions `{...}` of `text` and return their tokens.
///
/// Input: any text (template, tag attribute value, fragment). Output: tokens in
/// source order with byte ranges. Text inside `{{ vue }}`, `${js}` and inside the
/// bodies of `<script>` and `<style>` is left untouched. Never panics.
pub fn scan_inline(text: &str) -> Vec<Token> {
    expressions(text, true)
        .into_iter()
        .flat_map(|e| e.tokens)
        .collect()
}

/// Find every expression. With `skip_raw_text`, `<script>`/`<style>` bodies are skipped.
pub(crate) fn expressions(text: &str, skip_raw_text: bool) -> Vec<Expr> {
    let b = text.as_bytes();
    let mut out = Vec::new();
    let mut jump: Option<(usize, usize)> = None;
    let mut i = 0;
    while i < b.len() {
        if let Some((from, to)) = jump
            && i >= from
        {
            i = to;
            jump = None;
            continue;
        }
        match b[i] {
            b'<' if skip_raw_text && jump.is_none() => {
                jump = raw_text_body(b, i);
                i += 1;
            }
            b'$' if b.get(i + 1) == Some(&b'{') => i = skip_balanced(b, i + 1),
            b'{' if b.get(i + 1) == Some(&b'{') => {
                i = find(b, i + 2, b"}}").map_or(i + 2, |e| e + 2);
            }
            b'{' => {
                if starts_expr(b.get(i + 1).copied())
                    && let Some(e) = lex_expr(text, i)
                {
                    i = e.range.end;
                    out.push(e);
                } else {
                    i += 1;
                }
            }
            _ => i += 1,
        }
    }
    out
}

fn starts_expr(c: Option<u8>) -> bool {
    matches!(c, Some(c) if c.is_ascii_alphanumeric() || matches!(c, b'_' | b'(' | b'\'' | b'"'))
}

/// Index just after the `}` matching the `{` at `open` (or `open + 1` if unbalanced).
fn skip_balanced(b: &[u8], open: usize) -> usize {
    let mut depth = 0usize;
    for (k, &c) in b.iter().enumerate().skip(open) {
        match c {
            b'{' => depth += 1,
            b'}' => {
                depth -= 1;
                if depth == 0 {
                    return k + 1;
                }
            }
            _ => {}
        }
    }
    open + 1
}

pub(crate) fn find(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from > b.len() {
        return None;
    }
    b[from..]
        .windows(needle.len())
        .position(|w| w == needle)
        .map(|p| p + from)
}

fn find_ci(b: &[u8], from: usize, needle: &[u8]) -> Option<usize> {
    if from > b.len() {
        return None;
    }
    b[from..]
        .windows(needle.len())
        .position(|w| w.eq_ignore_ascii_case(needle))
        .map(|p| p + from)
}

/// For an opening `<script` or `<style` tag at `at`, the byte range of its body.
fn raw_text_body(b: &[u8], at: usize) -> Option<(usize, usize)> {
    for (open, close) in [(&b"<script"[..], &b"</script"[..]), (b"<style", b"</style")] {
        let end = at + open.len();
        if b.len() > end
            && b[at..end].eq_ignore_ascii_case(open)
            && matches!(b[end], b' ' | b'\t' | b'\r' | b'\n' | b'>' | b'/')
        {
            let gt = b[end..].iter().position(|&c| c == b'>')? + end;
            if b[gt - 1] == b'/' {
                return None;
            }
            let body_end = find_ci(b, gt + 1, close).unwrap_or(b.len());
            return Some((gt + 1, body_end));
        }
    }
    None
}

/// End (exclusive) of the string literal opening at `i`, or `None` if unterminated.
pub(crate) fn string_end(b: &[u8], i: usize, limit: usize) -> Option<usize> {
    let q = b[i];
    let mut j = i + 1;
    while j < limit {
        if b[j] == b'\\' {
            j += 2;
        } else if b[j] == q {
            return Some(j + 1);
        } else {
            j += 1;
        }
    }
    None
}

fn is_word(c: u8) -> bool {
    c.is_ascii_alphanumeric() || c == b'_'
}

fn word_end(b: &[u8], mut i: usize) -> usize {
    while i < b.len() && is_word(b[i]) {
        i += 1;
    }
    i
}

/// End of `name.sub.sub` (segments start with a letter); `b[from]` must be a letter.
fn dotted_name_end(b: &[u8], from: usize) -> usize {
    let mut i = from;
    loop {
        i = word_end(b, i);
        if b.get(i) == Some(&b'.') && b.get(i + 1).is_some_and(|c| c.is_ascii_alphabetic()) {
            i += 1;
        } else {
            return i;
        }
    }
}

fn tok(kind: TokenKind, range: Range<usize>) -> Token {
    Token { kind, range }
}

/// Tokenize the expression whose `{` is at `start`; `None` if it never closes.
fn lex_expr(text: &str, start: usize) -> Option<Expr> {
    let b = text.as_bytes();
    let limit = b.len().min(start + MAX_EXPR);
    let mut toks: Vec<Token> = Vec::new();
    let (mut depth, mut pending_q, mut i) = (0usize, 0usize, start);
    while i < limit {
        let c = b[i];
        match c {
            b'{' => {
                toks.push(tok(TokenKind::Brace, i..i + 1));
                depth += 1;
                i += 1;
            }
            b'}' => {
                toks.push(tok(TokenKind::Brace, i..i + 1));
                depth -= 1;
                i += 1;
                if depth == 0 {
                    return Some(Expr {
                        range: start..i,
                        tokens: toks,
                    });
                }
            }
            b'(' | b')' => {
                if c == b'(' {
                    pending_q = 0;
                }
                toks.push(tok(TokenKind::Paren, i..i + 1));
                i += 1;
            }
            b'\'' | b'"' => {
                let end = string_end(b, i, limit)?;
                toks.push(tok(TokenKind::String, i..end));
                i = end;
            }
            b'0'..=b'9' => {
                let mut j = i;
                while j < limit && b[j].is_ascii_digit() {
                    j += 1;
                }
                if b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(u8::is_ascii_digit) {
                    j += 1;
                    while j < limit && b[j].is_ascii_digit() {
                        j += 1;
                    }
                }
                toks.push(tok(TokenKind::Number, i..j));
                i = j;
            }
            b'-' if b.get(i + 1) == Some(&b'>') => {
                toks.push(tok(TokenKind::Pipe, i..i + 2));
                i += 2;
            }
            b'+' | b'-' | b'*' | b'/' | b'%' | b'<' | b'>' | b'!' | b'&' | b'|' | b'=' | b'?' => {
                let mut j = i;
                while j < limit
                    && matches!(
                        b[j],
                        b'+' | b'-'
                            | b'*'
                            | b'/'
                            | b'%'
                            | b'<'
                            | b'>'
                            | b'!'
                            | b'&'
                            | b'|'
                            | b'='
                            | b'?'
                    )
                    && !(b[j] == b'-' && b.get(j + 1) == Some(&b'>'))
                {
                    if b[j] == b'?' {
                        pending_q += 1;
                    }
                    j += 1;
                }
                toks.push(tok(TokenKind::Operator, i..j));
                i = j;
            }
            b',' => {
                pending_q = 0;
                i += 1;
            }
            b':' => {
                pending_q = pending_q.saturating_sub(1);
                i += 1;
            }
            _ if c.is_ascii_alphabetic() || c == b'_' => {
                let w_end = word_end(b, i);
                // ViewHelper: prefix:name.sub followed by `(`
                if b.get(w_end) == Some(&b':')
                    && b.get(w_end + 1).is_some_and(u8::is_ascii_alphabetic)
                {
                    let n_end = dotted_name_end(b, w_end + 1);
                    if b.get(n_end) == Some(&b'(') {
                        toks.push(tok(TokenKind::ViewHelper, i..n_end));
                        i = n_end;
                        continue;
                    }
                }
                // variable path
                toks.push(tok(TokenKind::Variable, i..w_end));
                let mut j = w_end;
                let mut single = true;
                while b.get(j) == Some(&b'.') && b.get(j + 1).is_some_and(|&c| is_word(c)) {
                    let e = word_end(b, j + 1);
                    toks.push(tok(TokenKind::Property, j + 1..e));
                    j = e;
                    single = false;
                }
                if single && pending_q == 0 {
                    let mut k = j;
                    while k < limit && matches!(b[k], b' ' | b'\t' | b'\r' | b'\n') {
                        k += 1;
                    }
                    if b.get(k) == Some(&b':')
                        && b.get(k + 1) != Some(&b':')
                        && let Some(t) = toks
                            .iter_mut()
                            .rev()
                            .find(|t| t.kind == TokenKind::Variable)
                    {
                        t.kind = TokenKind::ArgumentName;
                    }
                }
                i = j;
            }
            _ => i += text[i..].chars().next().map_or(1, char::len_utf8),
        }
    }
    None
}
