//! The assembler: platodb assembly text in, a `Program` out (spec 7).
//! One line holds one directive or one instruction, with an optional
//! label in front and an optional comment after `;`:
//!
//! ```text
//! .program scan
//! .param r0 text
//! .cursor c0 kv read
//! loop:   next c0, loop      ; jump back while there is a next key
//! ```
//!
//! Two passes, as in every assembler since the 1950s: the first records
//! where each label is, the second turns names into numbers.

use crate::op::{Arg, Instr, Op};
use crate::program::{CursorDecl, Mode, Program, RegDecl, ResultCol, Type};
use platodb_format::literal::parse_value;
use platodb_format::{Value, row};
use std::collections::HashMap;
use std::fmt;

/// What was wrong, and on which line (counted from 1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct AsmError {
    pub line: usize,
    pub what: String,
}

impl fmt::Display for AsmError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "line {}: {}", self.line, self.what)
    }
}

impl std::error::Error for AsmError {}

/// An instruction seen in the first pass: its line, opcode and operand
/// texts, which the second pass turns into numbers.
struct Pending<'s> {
    line: usize,
    op: Op,
    operands: Vec<&'s str>,
}

pub fn assemble(src: &str) -> Result<Program, AsmError> {
    let mut p = Program {
        name: String::new(),
        consts: Vec::new(),
        regs: Vec::new(),
        cursors: Vec::new(),
        code: Vec::new(),
        results: Vec::new(),
    };
    let mut labels: HashMap<&str, usize> = HashMap::new();
    let mut pending: Vec<Pending> = Vec::new();
    for (i, raw) in src.lines().enumerate() {
        let line = i + 1;
        let err = |what: String| AsmError { line, what };
        let mut text = strip_comment(raw).trim();
        if text.starts_with('.') {
            if !pending.is_empty() {
                return Err(err("directives come before the code".into()));
            }
            directive(&mut p, text).map_err(err)?;
            continue;
        }
        // A label: a name and a colon in front of the instruction.
        if let Some((name, rest)) = text.split_once(':')
            && is_name(name.trim())
        {
            let name = name.trim();
            if labels.insert(name, pending.len()).is_some() {
                return Err(err(format!("label '{name}' defined twice")));
            }
            text = rest.trim();
        }
        if text.is_empty() {
            continue;
        }
        let (mnemonic, rest) =
            text.split_once(char::is_whitespace).unwrap_or((text, ""));
        let op = Op::from_name(mnemonic)
            .ok_or_else(|| err(format!("unknown instruction '{mnemonic}'")))?;
        let operands = split_operands(rest.trim());
        if operands.len() != op.args().len() {
            return Err(err(format!(
                "{mnemonic} takes {} operands, found {}",
                op.args().len(),
                operands.len()
            )));
        }
        pending.push(Pending { line, op, operands });
    }
    if p.name.is_empty() {
        return Err(AsmError {
            line: 1,
            what: "no .program directive".into(),
        });
    }
    for ins in &pending {
        let err = |what: String| AsmError {
            line: ins.line,
            what,
        };
        let mut a = [0u32; 3];
        let mut slot = 0;
        for (arg, text) in ins.op.args().iter().zip(&ins.operands) {
            let v = operand(&mut p, &labels, *arg, text).map_err(err)?;
            for x in v {
                a[slot] = x;
                slot += 1;
            }
        }
        p.code.push(Instr { op: ins.op, a });
    }
    // The loader's checks, so that what assembles also loads.
    p.check().map_err(|(i, what)| AsmError {
        line: pending.get(i).map_or(1, |ins| ins.line),
        what,
    })?;
    Ok(p)
}

/// One operand's text to its slot values (two for a register run).
fn operand(
    p: &mut Program,
    labels: &HashMap<&str, usize>,
    arg: Arg,
    text: &str,
) -> Result<Vec<u32>, String> {
    let n = |v: usize| vec![v as u32];
    Ok(match arg {
        Arg::Reg => n(number(text, 'r', p.regs.len(), "register")?),
        Arg::Cur => n(number(text, 'c', p.cursors.len(), "cursor")?),
        Arg::Regs => {
            let (a, b) = text
                .split_once("..")
                .ok_or(format!("expected registers rA..rB, found '{text}'"))?;
            let a = number(a, 'r', p.regs.len(), "register")?;
            let b = number(b, 'r', p.regs.len(), "register")?;
            if b < a {
                return Err(format!("empty register run '{text}'"));
            }
            vec![a as u32, (b - a + 1) as u32]
        }
        Arg::Const if is_ref(text, 'k') => {
            n(number(text, 'k', p.consts.len(), "constant")?)
        }
        Arg::Const => n(intern(p, parse_value(text)?)?),
        Arg::Label => {
            n(*labels.get(text).ok_or(format!("unknown label '{text}'"))?)
        }
        // u32, the slot's size, on every target (usize is 32 bits on wasm32).
        Arg::Num => vec![
            text.parse::<u32>()
                .map_err(|_| format!("bad number '{text}'"))?,
        ],
        Arg::Mode => n(match text {
            "read" => Mode::Read as usize,
            "write" => Mode::Write as usize,
            _ => return Err(format!("expected read or write, found '{text}'")),
        }),
    })
}

/// A literal operand goes into the pool once: the same value written
/// twice is one constant. "Same" means the same bytes, so -0.0 and 0.0
/// stay two constants although they compare equal.
fn intern(p: &mut Program, v: Value) -> Result<usize, String> {
    let bytes = row::encode(std::slice::from_ref(&v));
    if let Some(i) = p
        .consts
        .iter()
        .position(|c| row::encode(std::slice::from_ref(c)) == bytes)
    {
        return Ok(i);
    }
    p.consts.push(v);
    Ok(p.consts.len() - 1)
}

fn directive(p: &mut Program, text: &str) -> Result<(), String> {
    let (word, rest) =
        text.split_once(char::is_whitespace).unwrap_or((text, ""));
    let rest = rest.trim();
    let words: Vec<&str> = rest.split_whitespace().collect();
    match (word, words.as_slice()) {
        (".program", [name]) if p.name.is_empty() => p.name = name.to_string(),
        (".program", _) if !p.name.is_empty() => {
            return Err("one .program per file".into());
        }
        (".reg" | ".param", [r, ty]) => {
            declared(r, 'r', p.regs.len(), "register")?;
            let ty =
                Type::from_name(ty).ok_or(format!("unknown type '{ty}'"))?;
            let param = word == ".param";
            p.regs.push(RegDecl { ty, param });
        }
        (".const", [k, ..]) => {
            declared(k, 'k', p.consts.len(), "constant")?;
            let literal = rest[k.len()..].trim();
            p.consts.push(parse_value(literal)?);
        }
        (".cursor", [c, keyspace, mode]) => {
            declared(c, 'c', p.cursors.len(), "cursor")?;
            let mode = match *mode {
                "read" => Mode::Read,
                "write" => Mode::Write,
                // Chapter 19: a column cursor, on a table's column copy.
                "columns" => Mode::Columns,
                m => {
                    return Err(format!(
                        "expected read, write or columns, found '{m}'"
                    ));
                }
            };
            let keyspace = keyspace.to_string();
            p.cursors.push(CursorDecl { keyspace, mode });
        }
        // Chapter 14: a sorter, a cursor on no keyspace (spec 2.3.1).
        (".sorter", [c]) => {
            declared(c, 'c', p.cursors.len(), "cursor")?;
            p.cursors.push(CursorDecl {
                keyspace: String::new(),
                mode: Mode::Sort,
            });
        }
        // Chapter 23: a top-N sorter keeps the first N pairs only.
        (".sorter", [c, "top", n]) => {
            declared(c, 'c', p.cursors.len(), "cursor")?;
            let keyspace = format!("top {n}");
            if crate::program::top_of(&keyspace).is_none() {
                return Err(format!(
                    "a top-N sorter keeps 0 to {} pairs, not '{n}'",
                    crate::sort::TOP_MAX
                ));
            }
            p.cursors.push(CursorDecl {
                keyspace,
                mode: Mode::Sort,
            });
        }
        // Chapter 23: a group table, and the registers each group keeps
        // (spec 2.3.5): `.group c2 r4 r5 r6`.
        (".group", [c, regs @ ..]) if !regs.is_empty() => {
            declared(c, 'c', p.cursors.len(), "cursor")?;
            p.cursors.push(CursorDecl {
                keyspace: regs.join(" "),
                mode: Mode::Group,
            });
        }
        // Chapter 15: a hash table, a cursor on no keyspace (2.3.2).
        (".hash", [c]) => {
            declared(c, 'c', p.cursors.len(), "cursor")?;
            p.cursors.push(CursorDecl {
                keyspace: String::new(),
                mode: Mode::Hash,
            });
        }
        // Chapter 16: an item cursor, over the items a JSON path takes
        // from a document (spec 2.3.3): `.items c0 '$.links[*]'`.
        (".items", [c, ..]) => {
            declared(c, 'c', p.cursors.len(), "cursor")?;
            let path = match parse_value(rest[c.len()..].trim()) {
                Ok(Value::Text(t)) => t,
                _ => return Err(format!("bad path in '{text}'")),
            };
            p.cursors.push(CursorDecl {
                keyspace: path,
                mode: Mode::Items,
            });
        }
        // Chapter 13: a column of the program's results, in order. A
        // name that is not a plain word is written as a text literal.
        (".result", [.., ty]) if words.len() >= 2 => {
            let name_text = rest[..rest.len() - ty.len()].trim();
            let name = match parse_value(name_text) {
                Ok(Value::Text(t)) if name_text.starts_with('\'') => t,
                _ if is_name(name_text) => name_text.to_string(),
                _ => return Err(format!("bad result name '{name_text}'")),
            };
            let ty =
                Type::from_name(ty).ok_or(format!("unknown type '{ty}'"))?;
            p.results.push(ResultCol { name, ty });
        }
        _ => return Err(format!("bad directive '{text}'")),
    }
    Ok(())
}

/// Declarations name their register, constant or cursor, and must come
/// in order (r0, r1, ...), so the text says which number each one gets.
fn declared(
    text: &str,
    prefix: char,
    next: usize,
    what: &str,
) -> Result<(), String> {
    match text
        .strip_prefix(prefix)
        .and_then(|n| n.parse::<usize>().ok())
    {
        Some(n) if n == next => Ok(()),
        _ => Err(format!("expected {what} {prefix}{next}, found '{text}'")),
    }
}

/// `r3` with prefix 'r' is 3, if the program declares that many.
fn number(
    text: &str,
    prefix: char,
    count: usize,
    what: &str,
) -> Result<usize, String> {
    let text = text.trim();
    let n = text
        .strip_prefix(prefix)
        .and_then(|n| n.parse::<usize>().ok())
        .ok_or(format!("expected a {what}, found '{text}'"))?;
    if n >= count {
        return Err(format!(
            "unknown {what} {text} (the program declares {count})"
        ));
    }
    Ok(n)
}

fn is_ref(text: &str, prefix: char) -> bool {
    text.strip_prefix(prefix)
        .is_some_and(|n| !n.is_empty() && n.bytes().all(|b| b.is_ascii_digit()))
}

fn is_name(s: &str) -> bool {
    let mut b = s.bytes();
    b.next()
        .is_some_and(|c| c.is_ascii_alphabetic() || c == b'_')
        && b.all(|c| c.is_ascii_alphanumeric() || c == b'_')
}

/// The text before a `;` that is not inside a quoted literal.
fn strip_comment(line: &str) -> &str {
    let mut quoted = false;
    for (i, c) in line.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            ';' if !quoted => return &line[..i],
            _ => {}
        }
    }
    line
}

/// Operands are separated by commas, except inside quotes.
fn split_operands(s: &str) -> Vec<&str> {
    if s.is_empty() {
        return Vec::new();
    }
    let mut out = Vec::new();
    let (mut quoted, mut start) = (false, 0);
    for (i, c) in s.char_indices() {
        match c {
            '\'' => quoted = !quoted,
            ',' if !quoted => {
                out.push(s[start..i].trim());
                start = i + 1;
            }
            _ => {}
        }
    }
    out.push(s[start..].trim());
    out
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn literals_with_commas_and_semicolons() {
        let p = assemble(
            ".program t\n.reg r0 text\n load r0, 'a, b; c' ; comment\n",
        )
        .unwrap();
        assert_eq!(p.consts, vec![Value::Text("a, b; c".into())]);
    }

    #[test]
    fn errors_name_the_line() {
        let e = assemble(".program t\n.reg r0 int\n\n move r0, r9\n");
        assert_eq!(
            e.unwrap_err().to_string(),
            "line 4: unknown register r9 (the program declares 1)"
        );
        let e = assemble(".program t\n jump nowhere\n").unwrap_err();
        assert_eq!(e.to_string(), "line 2: unknown label 'nowhere'");
    }
}
