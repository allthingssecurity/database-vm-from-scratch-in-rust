//! A pipeline language for platodb, as a plugin. A request names a
//! table and sends its rows through stages:
//!
//!     users | where id = 42 | follow follows | where city = 'Pune'
//!           | select name
//!
//! `where COLUMN OP LITERAL` keeps the rows that pass (OP is one of
//! = <> < <= > >=, the literal an integer or 'text'); `follow EDGE`
//! replaces each row by the rows its edges lead to; `select COLUMN, ...`
//! picks the columns to hand out (all of them without it). The plugin
//! compiles the request to platodb assembly, from the catalog the host
//! gives it; it never sees a row.
plato_plugin::export!(compile);

use std::fmt::Write;

/// Where a column's value is: key part n, or value column n.
#[derive(Clone, Copy)]
enum At {
    Key(u32),
    Value(u32),
}

struct Column {
    name: String,
    ty: String,
    at: At,
}

struct Table {
    name: String,
    columns: Vec<Column>,
}

struct Edge {
    table: String,
    from: String,
    to: String,
}

/// The host's lines: `table users id:int:k0 name:text:v0 ...` and
/// `edge follows users users`.
fn catalog(text: &str) -> (Vec<Table>, Vec<Edge>) {
    let (mut tables, mut edges) = (Vec::new(), Vec::new());
    for line in text.lines() {
        let w: Vec<&str> = line.split(' ').collect();
        match w.as_slice() {
            ["table", name, cols @ ..] => {
                let columns = cols
                    .iter()
                    .filter_map(|c| {
                        let mut p = c.split(':');
                        let (name, ty, at) = (p.next()?, p.next()?, p.next()?);
                        let n = at[1..].parse().ok()?;
                        let at = if at.starts_with('k') {
                            At::Key(n)
                        } else {
                            At::Value(n)
                        };
                        Some(Column {
                            name: name.into(),
                            ty: ty.into(),
                            at,
                        })
                    })
                    .collect();
                tables.push(Table {
                    name: name.to_string(),
                    columns,
                });
            }
            ["edge", table, from, to] => edges.push(Edge {
                table: table.to_string(),
                from: from.to_string(),
                to: to.to_string(),
            }),
            _ => {}
        }
    }
    (tables, edges)
}

#[derive(Clone, PartialEq)]
enum Token {
    Word(String),
    Int(i64),
    Text(String),
    Sym(&'static str),
}

fn show(t: Option<&Token>) -> String {
    match t {
        None => "at end of input".into(),
        Some(Token::Word(w)) => format!("at or near \"{w}\""),
        Some(Token::Int(n)) => format!("at or near \"{n}\""),
        Some(Token::Text(s)) => format!("at or near \"'{s}'\""),
        Some(Token::Sym(s)) => format!("at or near \"{s}\""),
    }
}

fn lex(src: &str) -> Result<Vec<Token>, String> {
    let b = src.as_bytes();
    let (mut out, mut i) = (Vec::new(), 0);
    while i < b.len() {
        let c = b[i];
        let start = i;
        if c.is_ascii_whitespace() {
            i += 1;
        } else if c.is_ascii_alphabetic() || c == b'_' {
            while i < b.len() && (b[i].is_ascii_alphanumeric() || b[i] == b'_')
            {
                i += 1;
            }
            out.push(Token::Word(src[start..i].to_ascii_lowercase()));
        } else if c.is_ascii_digit() || c == b'-' {
            i += 1;
            while i < b.len() && b[i].is_ascii_digit() {
                i += 1;
            }
            let n = src[start..i].parse().map_err(|_| {
                format!("syntax error at or near \"{}\"", &src[start..i])
            })?;
            out.push(Token::Int(n));
        } else if c == b'\'' {
            let mut s = String::new();
            i += 1;
            loop {
                match b.get(i) {
                    None => return Err("unterminated quoted string".into()),
                    Some(b'\'') if b.get(i + 1) == Some(&b'\'') => {
                        s.push('\'');
                        i += 2;
                    }
                    Some(b'\'') => break,
                    Some(_) => {
                        let ch = src[i..].chars().next().unwrap_or('?');
                        s.push(ch);
                        i += ch.len_utf8();
                    }
                }
            }
            i += 1;
            out.push(Token::Text(s));
        } else {
            let two = src.get(i..i + 2).unwrap_or("");
            let sym = match two {
                "<>" | "<=" | ">=" => two,
                _ => match c {
                    b'|' => "|",
                    b',' => ",",
                    b'=' => "=",
                    b'<' => "<",
                    b'>' => ">",
                    _ => {
                        let ch = src[i..].chars().next().unwrap_or('?');
                        return Err(format!(
                            "syntax error at or near \"{ch}\""
                        ));
                    }
                },
            };
            i += sym.len();
            let sym = ["<>", "<=", ">=", "|", ",", "=", "<", ">"]
                .into_iter()
                .find(|s| *s == sym)
                .unwrap_or("|");
            out.push(Token::Sym(sym));
        }
    }
    Ok(out)
}

enum Stage {
    Where(String, &'static str, Token),
    Follow(String),
    Select(Vec<String>),
}

/// `source { '|' stage }`, with at most one select, at the end.
fn parse(tokens: &[Token]) -> Result<(String, Vec<Stage>), String> {
    let mut at = 0;
    let next = |at: &mut usize| {
        *at += 1;
        tokens.get(*at - 1)
    };
    let word = |at: &mut usize| match next(at) {
        Some(Token::Word(w)) => Ok(w.clone()),
        t => Err(format!("syntax error {}", show(t))),
    };
    let source = word(&mut at)?;
    let mut stages = Vec::new();
    while at < tokens.len() {
        if next(&mut at) != Some(&Token::Sym("|")) {
            return Err(format!("syntax error {}", show(tokens.get(at - 1))));
        }
        if matches!(stages.last(), Some(Stage::Select(_))) {
            return Err("select must be the last stage".into());
        }
        let stage = match word(&mut at)?.as_str() {
            "where" => {
                let col = word(&mut at)?;
                let op = match next(&mut at) {
                    Some(Token::Sym(s)) if !matches!(*s, "|" | ",") => *s,
                    t => return Err(format!("syntax error {}", show(t))),
                };
                match next(&mut at) {
                    Some(lit @ (Token::Int(_) | Token::Text(_))) => {
                        Stage::Where(col, op, lit.clone())
                    }
                    t => return Err(format!("syntax error {}", show(t))),
                }
            }
            "follow" => Stage::Follow(word(&mut at)?),
            "select" => {
                let mut cols = vec![word(&mut at)?];
                while tokens.get(at) == Some(&Token::Sym(",")) {
                    at += 1;
                    cols.push(word(&mut at)?);
                }
                Stage::Select(cols)
            }
            w => {
                return Err(format!(
                    "no stage \"{w}\"; the stages are where, follow, select"
                ));
            }
        };
        stages.push(stage);
    }
    Ok((source, stages))
}

/// The program as it is written: declarations, then lines of code.
#[derive(Default)]
struct Gen {
    regs: Vec<String>,
    consts: Vec<String>,
    cursors: Vec<String>,
    results: Vec<String>,
    code: Vec<String>,
    labels: usize,
}

impl Gen {
    fn reg(&mut self, ty: &str) -> String {
        self.regs.push(ty.to_string());
        format!("r{}", self.regs.len() - 1)
    }

    fn cursor(&mut self, decl: String) -> String {
        let c = format!("c{}", self.cursors.len());
        self.cursors
            .push(format!(".{} {c}{decl}", decl_kind(&decl)));
        c
    }

    fn label(&mut self, what: &str) -> String {
        self.labels += 1;
        format!("{what}{}", self.labels)
    }

    fn op(&mut self, text: String) {
        self.code.push(format!("        {text}"));
    }

    fn at(&mut self, label: &str, text: String) {
        self.code.push(format!("{:<8}{text}", format!("{label}:")));
    }
}

/// `.cursor c0 users read` or `.sorter c2`: a sorter's decl is empty.
fn decl_kind(decl: &str) -> &'static str {
    if decl.is_empty() { "sorter" } else { "cursor" }
}

/// The row a stage sees: its table, and registers with its key and
/// value bytes.
struct Row<'a> {
    table: &'a Table,
    key: String,
    value: String,
}

fn read(g: &mut Gen, row: &Row, col: &Column, into: Option<String>) -> String {
    let r = into.unwrap_or_else(|| g.reg(&col.ty));
    match col.at {
        At::Key(n) => g.op(format!("key_column {r}, {}, {n}", row.key)),
        At::Value(n) => g.op(format!("column {r}, {}, {n}", row.value)),
    }
    r
}

fn column<'a>(t: &'a Table, name: &str) -> Result<&'a Column, String> {
    t.columns.iter().find(|c| c.name == name).ok_or_else(|| {
        format!("column \"{name}\" does not exist in {}", t.name)
    })
}

fn literal(t: &Token) -> (String, &'static str) {
    match t {
        Token::Int(n) => (n.to_string(), "int"),
        Token::Text(s) => (format!("'{}'", s.replace('\'', "''")), "text"),
        _ => (String::new(), ""),
    }
}

fn compile(catalog_text: &str, request: &str) -> Result<String, String> {
    let (tables, edges) = catalog(catalog_text);
    let (source, stages) = parse(&lex(request)?)?;
    let table = |name: &str| {
        tables
            .iter()
            .find(|t| t.name == name)
            .ok_or_else(|| format!("relation \"{name}\" does not exist"))
    };
    let mut g = Gen::default();
    let mut nexts: Vec<String> = Vec::new(); // the open loops' next lines
    let t = table(&source)?;
    let c = g.cursor(format!(" {} read", t.name));
    let mut opens = vec![c.clone()];
    let mut row = Row {
        table: t,
        key: g.reg("bytes"),
        value: g.reg("bytes"),
    };
    // A first `where` on a one-part key with `=` is a seek, not a scan.
    let mut rest = &stages[..];
    let seek = match stages.first() {
        Some(Stage::Where(col, "=", lit)) => {
            let k = t.columns.iter().filter(|c| matches!(c.at, At::Key(_)));
            let col = column(t, col)?;
            let (_, ty) = literal(lit);
            (k.count() == 1 && matches!(col.at, At::Key(0)) && ty == col.ty)
                .then_some(lit)
        }
        _ => None,
    };
    if let Some(lit) = seek {
        rest = &stages[1..];
        let (text, ty) = literal(lit);
        g.consts.push(text);
        let v = g.reg(ty);
        g.op(format!("load {v}, k{}", g.consts.len() - 1));
        let k = g.reg("bytes");
        g.op(format!("make_key {k}, {v}..{v}"));
        g.op(format!("seek_eq {c}, {k}, done"));
        g.op(format!("key {}, {c}", row.key));
        g.op(format!("value {}, {c}", row.value));
    } else {
        let top = g.label("scan");
        g.op(format!("first {c}, done"));
        g.at(&top, format!("key {}, {c}", row.key));
        g.op(format!("value {}, {c}", row.value));
        let n = g.label("next");
        nexts.push(format!("{n}:{c}, {top}"));
    }
    let skip = |nexts: &[String]| {
        nexts
            .last()
            .and_then(|n| n.split(':').next())
            .unwrap_or("done")
            .to_string()
    };
    let mut selected = false;
    for stage in rest {
        match stage {
            Stage::Where(name, op, lit) => {
                let col = column(row.table, name)?;
                let (text, ty) = literal(lit);
                if ty != col.ty {
                    return Err(format!(
                        "column \"{name}\" is of type {} but the value is \
                         {ty}",
                        col.ty
                    ));
                }
                let v = read(&mut g, &row, col, None);
                g.consts.push(text);
                let k = g.reg(ty);
                g.op(format!("load {k}, k{}", g.consts.len() - 1));
                let b = g.reg("bool");
                let name = match *op {
                    "=" => "eq",
                    "<>" => "ne",
                    "<" => "lt",
                    "<=" => "le",
                    ">" => "gt",
                    _ => "ge",
                };
                g.op(format!("{name} {b}, {v}, {k}"));
                g.op(format!("jump_if_not {b}, {}", skip(&nexts)));
            }
            Stage::Follow(name) => {
                let e = edges
                    .iter()
                    .find(|e| &e.table == name)
                    .ok_or_else(|| format!("{name} is not an edge table"))?;
                if e.from != row.table.name {
                    return Err(format!(
                        "{name} leads from {}, not from {}",
                        e.from, row.table.name
                    ));
                }
                let to = table(&e.to)?;
                // The vertex's key part 0 is the edge key's first part
                // (the host lists only such edges): expand finds them.
                let id = g.reg("int");
                g.op(format!("key_column {id}, {}, 0", row.key));
                let s = g.cursor(String::new());
                let ec = g.cursor(format!(" {} read", e.table));
                let tc = g.cursor(format!(" {} read", to.name));
                opens.extend([ec.clone(), tc.clone()]);
                g.op(format!("expand {s}, {ec}, {id}"));
                g.op(format!("first {s}, {}", skip(&nexts)));
                let top = g.label("edge");
                let n = g.label("next");
                let (ek, dst, k) =
                    (g.reg("bytes"), g.reg("int"), g.reg("bytes"));
                g.at(&top, format!("key {ek}, {s}"));
                g.op(format!("key_column {dst}, {ek}, 1"));
                g.op(format!("make_key {k}, {dst}..{dst}"));
                g.op(format!("seek_eq {tc}, {k}, {n}"));
                row = Row {
                    table: to,
                    key: g.reg("bytes"),
                    value: g.reg("bytes"),
                };
                g.op(format!("key {}, {tc}", row.key));
                g.op(format!("value {}, {tc}", row.value));
                nexts.push(format!("{n}:{s}, {top}"));
            }
            Stage::Select(names) => {
                selected = true;
                emit(&mut g, &row, names)?;
            }
        }
    }
    if !selected {
        let all: Vec<String> =
            row.table.columns.iter().map(|c| c.name.clone()).collect();
        emit(&mut g, &row, &all)?;
    }
    for n in nexts.iter().rev() {
        let (label, rest) = n.split_once(':').unwrap_or(("next", n));
        g.at(label, format!("next {rest}"));
    }
    g.at("done", "halt".into());
    Ok(text(&g, &opens))
}

/// Reads the columns into consecutive registers and emits them.
fn emit(g: &mut Gen, row: &Row, names: &[String]) -> Result<(), String> {
    let cols: Vec<&Column> = names
        .iter()
        .map(|n| column(row.table, n))
        .collect::<Result<_, _>>()?;
    let regs: Vec<String> = cols.iter().map(|c| g.reg(&c.ty)).collect();
    for (c, r) in cols.iter().zip(&regs) {
        read(g, row, c, Some(r.clone()));
        g.results.push(format!(".result {} {}", c.name, c.ty));
    }
    let (first, last) = (&regs[0], &regs[regs.len() - 1]);
    g.op(format!("emit {first}..{last}"));
    Ok(())
}

fn text(g: &Gen, opens: &[String]) -> String {
    let mut out = String::from(".program pipeline\n");
    for (i, ty) in g.regs.iter().enumerate() {
        let _ = writeln!(out, ".reg r{i} {ty}");
    }
    for (i, k) in g.consts.iter().enumerate() {
        let _ = writeln!(out, ".const k{i} {k}");
    }
    for c in g.cursors.iter().chain(&g.results) {
        let _ = writeln!(out, "{c}");
    }
    out.push_str("\n        begin read\n");
    for c in opens {
        let _ = writeln!(out, "        open {c}");
    }
    for l in &g.code {
        let _ = writeln!(out, "{l}");
    }
    out
}
