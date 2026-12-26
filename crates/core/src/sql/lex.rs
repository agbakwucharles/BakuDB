//! A tokenizer that knows each engine's strings, comments and quoting.
//! It does not validate SQL. It only has to know where strings and comments end.

use crate::model::Engine;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Tok {
    Space,
    Comment,
    Word,
    QuotedIdent,
    Str,
    Number,
    /// `$1`, `:name`, `?`, and `@name` or `$name` in SQLite
    Param,
    Symbol,
}

#[derive(Debug, Clone, Copy)]
pub struct Token {
    pub kind: Tok,
    pub start: usize,
    pub end: usize,
    /// The input ended inside this string or comment.
    pub open: bool,
}

fn word_start(c: char) -> bool {
    c.is_alphabetic() || c == '_'
}
fn word_char(c: char) -> bool {
    c.is_alphanumeric() || c == '_' || c == '$'
}

pub fn tokens(e: Engine, s: &str) -> Vec<Token> {
    let mut out: Vec<Token> = Vec::new();
    let mut i = 0;
    while i < s.len() {
        let (kind, end, open) = next(e, s, i, out.last());
        out.push(Token { kind, start: i, end, open });
        i = end;
    }
    out
}

/// Index after the closing quote. A doubled quote stays inside.
fn quoted(s: &str, from: usize, q: u8, backslash: bool) -> (usize, bool) {
    let b = s.as_bytes();
    let mut i = from;
    while i < b.len() {
        if backslash && b[i] == b'\\' {
            i += 2;
        } else if b[i] == q {
            if b.get(i + 1) == Some(&q) {
                i += 2;
            } else {
                return (i + 1, false);
            }
        } else {
            i += 1;
        }
    }
    (s.len(), true)
}

fn while_char(s: &str, from: usize, f: impl Fn(char) -> bool) -> usize {
    s[from..].char_indices().find(|(_, c)| !f(*c)).map_or(s.len(), |(n, _)| from + n)
}

fn next(e: Engine, s: &str, i: usize, prev: Option<&Token>) -> (Tok, usize, bool) {
    let b = s.as_bytes();
    let c = s[i..].chars().next().unwrap_or(' ');
    let at = |n: usize| b.get(i + n).copied().unwrap_or(0);
    let mysql = e.is_mysql();
    let line = |from: usize| s[from..].find('\n').map_or(s.len(), |n| from + n);
    if c.is_whitespace() {
        return (Tok::Space, while_char(s, i, char::is_whitespace), false);
    }
    // MySQL needs a space after the dashes, so `5--3` stays arithmetic there.
    if c == '-' && at(1) == b'-' && (!mysql || i + 2 >= b.len() || at(2).is_ascii_whitespace()) {
        return (Tok::Comment, line(i), false);
    }
    if c == '#' && mysql {
        return (Tok::Comment, line(i), false);
    }
    if c == '/' && at(1) == b'*' {
        let mut depth = 1;
        let mut j = i + 2;
        while j < b.len() {
            if b[j] == b'*' && b.get(j + 1) == Some(&b'/') {
                j += 2;
                depth -= 1;
                if depth == 0 {
                    // MySQL runs the text inside `/*! … */`.
                    let kind = if mysql && (at(2) == b'!' || s[i..].starts_with("/*M!")) { Tok::Word } else { Tok::Comment };
                    return (kind, j, false);
                }
            } else if e == Engine::Postgres && b[j] == b'/' && b.get(j + 1) == Some(&b'*') {
                depth += 1;
                j += 2;
            } else {
                j += 1;
            }
        }
        return (Tok::Comment, s.len(), true);
    }
    match c {
        '\'' => {
            let (end, open) = quoted(s, i + 1, b'\'', mysql);
            return (Tok::Str, end, open);
        }
        '"' => {
            let (end, open) = quoted(s, i + 1, b'"', mysql);
            return (if mysql { Tok::Str } else { Tok::QuotedIdent }, end, open);
        }
        '`' if e != Engine::Postgres => {
            let (end, open) = quoted(s, i + 1, b'`', false);
            return (Tok::QuotedIdent, end, open);
        }
        '[' if e == Engine::Sqlite => {
            return s[i..].find(']').map_or((Tok::QuotedIdent, s.len(), true), |n| (Tok::QuotedIdent, i + n + 1, false));
        }
        'e' | 'E' if e == Engine::Postgres && at(1) == b'\'' => {
            let (end, open) = quoted(s, i + 2, b'\'', true);
            return (Tok::Str, end, open);
        }
        '$' if e == Engine::Postgres => {
            if at(1).is_ascii_digit() {
                return (Tok::Param, while_char(s, i + 1, |c| c.is_ascii_digit()), false);
            }
            let tag_end = while_char(s, i + 1, |c| c.is_alphanumeric() || c == '_');
            if b.get(tag_end) == Some(&b'$') {
                let tag = &s[i..=tag_end];
                return match s[tag_end + 1..].find(tag) {
                    Some(n) => (Tok::Str, tag_end + 1 + n + tag.len(), false),
                    None => (Tok::Str, s.len(), true),
                };
            }
        }
        '$' | '@' if e == Engine::Sqlite && s[i + 1..].starts_with(word_start) => {
            return (Tok::Param, while_char(s, i + 1, word_char), false);
        }
        '@' if mysql => {
            let from = i + if at(1) == b'@' { 2 } else { 1 };
            return (Tok::Word, while_char(s, from, |c| word_char(c) || c == '.').max(from), false);
        }
        '?' if e != Engine::Postgres => return (Tok::Param, while_char(s, i + 1, |c| c.is_ascii_digit()), false),
        ':' => {
            if at(1) == b':' || at(1) == b'=' {
                return (Tok::Symbol, i + 2, false);
            }
            // `a[1:n]` is an array slice, not a parameter.
            let slice = prev.is_some_and(|t| t.kind == Tok::Number || matches!(&s[t.start..t.end], "[" | "]"));
            if !slice && s[i + 1..].starts_with(word_start) {
                return (Tok::Param, while_char(s, i + 1, |c| c.is_alphanumeric() || c == '_'), false);
            }
        }
        _ => {}
    }
    if word_start(c) {
        return (Tok::Word, while_char(s, i, word_char), false);
    }
    if c.is_ascii_digit() || (c == '.' && at(1).is_ascii_digit()) {
        let mut end = while_char(s, i, |c| c.is_ascii_alphanumeric() || c == '.' || c == '_');
        if s[i..end].ends_with(['e', 'E']) && !s[i..end].starts_with("0x") && matches!(b.get(end), Some(b'+' | b'-')) {
            end = while_char(s, end + 1, |c| c.is_ascii_digit());
        }
        return (Tok::Number, end, false);
    }
    (Tok::Symbol, i + c.len_utf8(), false)
}
