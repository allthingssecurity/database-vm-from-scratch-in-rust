//! The lexer: SQL text in, tokens out. A **token** is the smallest piece
//! of text the grammar cares about: a word (`SELECT`, `users`), a number
//! (`42`, `2.5`), a quoted string (`'Pune'`), a parameter (`$1`, `?`) or a
//! symbol (`(`, `<=`, `::`). Spaces and comments separate tokens and are
//! dropped. Each token keeps the byte offset where it starts, so an error
//! can point at it, as PostgreSQL's caret does.
//!
//! Keywords are not special here: `select` is a word like `users`, and
//! the parser decides by position what a word means. Unquoted words are
//! folded to lower case (SQL's rule, and PostgreSQL's); a "quoted" name
//! keeps its case.

use crate::SqlError;

#[derive(Debug, Clone, PartialEq)]
pub enum Tok {
    /// An unquoted word, folded to lower case: a keyword or a name.
    Word(String),
    /// A "quoted" name, exactly as written (`""` is one quote).
    Quoted(String),
    /// A number as written: digits, a point, an exponent.
    Number(String),
    /// A 'string', with `''` turned into one quote.
    Str(String),
    /// A binary string, `X'00ff'`.
    Bytes(Vec<u8>),
    /// `$3` is Some(3); `?` is None, numbered by the parser.
    Param(Option<u32>),
    /// Punctuation and operators.
    Sym(&'static str),
    /// The end of the text.
    End,
}

#[derive(Debug, Clone, PartialEq)]
pub struct Token {
    pub tok: Tok,
    /// Byte offset of the first character.
    pub pos: usize,
    /// The text it was made from.
    pub text: String,
}

/// Longest first, so `<=` is one token and not `<` then `=`.
// Chapter 17: brackets and braces, for SQL/PGQ's edge patterns
// `-[e IS follows]->` and quantifiers `{1,3}`. `->` and `<-` stay two
// tokens each, so that `id<-1` still compares with minus one.
const SYMBOLS: [&str; 23] = [
    "::", "<=", ">=", "<>", "!=", "||", "(", ")", ",", ";", ".", "*", "+", "-",
    "/", "%", "=", "<", ">", "[", "]", "{", "}",
];

/// PostgreSQL's error for a token that never ends: the code is 42601
/// (`syntax_error`), and the text quotes the start of the token.
fn unterminated(what: &str, src: &str, at: usize) -> SqlError {
    let near: String = src[at..].chars().take(20).collect();
    SqlError::new(
        "42601",
        format!("unterminated {what} at or near \"{near}\""),
        at,
    )
}

pub fn tokens(src: &str) -> Result<Vec<Token>, SqlError> {
    let b = src.as_bytes();
    let mut out = Vec::new();
    let mut i = 0;
    while i < b.len() {
        let c = b[i];
        let start = i;
        if c.is_ascii_whitespace() {
            i += 1;
            continue;
        }
        // `--` to the end of the line, `/* ... */` (not nested here).
        if src[i..].starts_with("--") {
            i = src[i..].find('\n').map_or(b.len(), |n| i + n);
            continue;
        }
        if src[i..].starts_with("/*") {
            let end = src[i + 2..]
                .find("*/")
                .ok_or_else(|| unterminated("/* comment", src, i))?;
            i += end + 4;
            continue;
        }
        let tok = if c == b'\'' {
            let (s, end) = quoted(src, i, b'\'')
                .ok_or_else(|| unterminated("quoted string", src, start))?;
            i = end;
            Tok::Str(s)
        } else if c == b'"' {
            let (s, end) = quoted(src, i, b'"')
                .ok_or_else(|| unterminated("quoted identifier", src, start))?;
            i = end;
            if s.is_empty() {
                return Err(SqlError::new(
                    "42601",
                    "zero-length delimited identifier at or near \"\"\"\"",
                    start,
                ));
            }
            Tok::Quoted(s)
        } else if (c == b'x' || c == b'X') && b.get(i + 1) == Some(&b'\'') {
            let (s, end) = quoted(src, i + 1, b'\'')
                .ok_or_else(|| unterminated("quoted string", src, start))?;
            i = end;
            // PostgreSQL's message names the first digit that is not
            // one; X'..' is bytes here (SQLite's blob literal), so it
            // also needs whole bytes.
            let msg = match s.chars().find(|c| !c.is_ascii_hexdigit()) {
                Some(c) => format!("\"{c}\" is not a valid hexadecimal digit"),
                None if s.len() % 2 == 1 => {
                    format!("X'{s}' has an odd number of hexadecimal digits")
                }
                None => String::new(),
            };
            match platodb_format::literal::parse_hex(&s) {
                Some(bytes) if msg.is_empty() => Tok::Bytes(bytes),
                _ => return Err(SqlError::new("22P02", msg, start)),
            }
        } else if c.is_ascii_alphabetic() || c == b'_' || c >= 0x80 {
            while i < b.len()
                && (b[i].is_ascii_alphanumeric()
                    || b[i] == b'_'
                    || b[i] == b'$'
                    || b[i] >= 0x80)
            {
                i += 1;
            }
            Tok::Word(src[start..i].to_lowercase())
        } else if c.is_ascii_digit()
            || (c == b'.' && b.get(i + 1).is_some_and(u8::is_ascii_digit))
        {
            i = number_end(b, i);
            Tok::Number(src[start..i].to_string())
        } else if c == b'$' && b.get(i + 1).is_some_and(u8::is_ascii_digit) {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let n = src[start + 1..i].parse::<u32>().ok().filter(|&n| n > 0);
            let n = n.ok_or_else(|| {
                SqlError::new(
                    "42P02",
                    format!("there is no parameter {}", &src[start..i]),
                    start,
                )
            })?;
            Tok::Param(Some(n))
        } else if c == b'?' {
            i += 1;
            Tok::Param(None)
        } else if let Some(s) =
            SYMBOLS.iter().find(|s| src[i..].starts_with(**s))
        {
            i += s.len();
            Tok::Sym(s)
        } else {
            let ch = src[i..].chars().next().unwrap_or('?');
            return Err(SqlError::new(
                "42601",
                format!("syntax error at or near \"{ch}\""),
                start,
            ));
        };
        out.push(Token {
            tok,
            pos: start,
            text: src[start..i].to_string(),
        });
    }
    out.push(Token {
        tok: Tok::End,
        pos: src.len(),
        text: String::new(),
    });
    Ok(out)
}

/// A quoted token starting at `at` with quote `q`: its content with
/// doubled quotes undoubled, and the offset after the closing quote.
fn quoted(src: &str, at: usize, q: u8) -> Option<(String, usize)> {
    let b = src.as_bytes();
    let mut s = String::new();
    let mut i = at + 1;
    let mut from = i;
    loop {
        let n = src[i..].bytes().position(|c| c == q)?;
        i += n;
        if b.get(i + 1) == Some(&q) {
            s.push_str(&src[from..=i]);
            i += 2;
            from = i;
            continue;
        }
        s.push_str(&src[from..i]);
        return Some((s, i + 1));
    }
}

/// Digits, then an optional fraction, then an optional exponent.
fn number_end(b: &[u8], mut i: usize) -> usize {
    let digits = |b: &[u8], mut i: usize| {
        while i < b.len() && b[i].is_ascii_digit() {
            i += 1;
        }
        i
    };
    i = digits(b, i);
    if b.get(i) == Some(&b'.') {
        i = digits(b, i + 1);
    }
    if matches!(b.get(i), Some(b'e' | b'E')) {
        let mut j = i + 1;
        if matches!(b.get(j), Some(b'+' | b'-')) {
            j += 1;
        }
        if b.get(j).is_some_and(u8::is_ascii_digit) {
            i = digits(b, j);
        }
    }
    i
}

#[cfg(test)]
mod tests {
    use super::*;

    fn toks(s: &str) -> Vec<Tok> {
        tokens(s).unwrap().into_iter().map(|t| t.tok).collect()
    }

    #[test]
    fn a_select_in_tokens() {
        assert_eq!(
            toks("SELECT name FROM users WHERE city = 'Pune'"),
            vec![
                Tok::Word("select".into()),
                Tok::Word("name".into()),
                Tok::Word("from".into()),
                Tok::Word("users".into()),
                Tok::Word("where".into()),
                Tok::Word("city".into()),
                Tok::Sym("="),
                Tok::Str("Pune".into()),
                Tok::End,
            ]
        );
    }

    #[test]
    fn longest_symbol_quotes_and_comments() {
        assert_eq!(
            toks("a<=b -- no\n'it''s' \"Mixed\"\"Case\" /* x */ $2 ? 1.5e3"),
            vec![
                Tok::Word("a".into()),
                Tok::Sym("<="),
                Tok::Word("b".into()),
                Tok::Str("it's".into()),
                Tok::Quoted("Mixed\"Case".into()),
                Tok::Param(Some(2)),
                Tok::Param(None),
                Tok::Number("1.5e3".into()),
                Tok::End,
            ]
        );
    }

    #[test]
    fn errors_point_at_the_token() {
        let e = tokens("SELECT 'abc").unwrap_err();
        assert_eq!(e.code, "42601");
        assert_eq!(e.msg, "unterminated quoted string at or near \"'abc\"");
        assert_eq!(e.pos, Some(7));
    }
}
