//! `platodb shell [--mode MODE] [FILE]` (chapter 21): the interactive
//! shell, modelled on the sqlite3 command line. Statements end with `;`
//! and may span lines; lines that start with `.` are dot commands, which
//! the shell runs itself (`.help` lists them). Without FILE, the database
//! lives in memory until the shell ends.
//!
//! On a terminal, lines are read with line editing and a history kept in
//! `~/.platodb_history` (PLATODB_HISTORY names another file), and results
//! print as tables. Reading a script from a pipe or a file, the shell
//! prints no prompt and the default mode is `rows`: what `platodb sql`
//! prints, line for line. sqlite3 makes the same split (its interactive
//! default is a box, its script default the plain `list` mode).

use crate::dump;
use crate::inspect::options;
use crate::vm::System;
use platodb::{Database, Error, Source, Value, files, script};
use platodb_store::MemVfs;
use std::io::{BufRead, IsTerminal, Write};
use std::path::{Path, PathBuf};

const HELP: &str = "\
.dump [TABLE]          the database (or one table) as statements
.export FILE           the database as one file (a snapshot)
.help                  this list
.import FILE TABLE     rows from a CSV file with a header line
.kv REQUEST            a key-value request, or create/drop/keyspaces
.mode [MODE]           rows, list, csv, table or line
.open FILE             close this database and open FILE
.quit                  leave (also .exit, or end of input)
.read FILE             run the statements and commands in FILE
.schema [NAME]         the statements that made the tables and indexes
.tables                the tables";

/// How results print.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Mode {
    /// What `platodb sql` prints: columns, rows as literals, counts.
    Rows,
    /// Values as text separated by `|`, NULL as nothing (sqlite3's).
    List,
    /// RFC 4180: a header line, then fields quoted where they must be.
    Csv,
    /// Boxes of `+`, `-` and `|`, numbers to the right.
    Table,
    /// One `name = value` line per column, rows apart.
    Line,
}

impl Mode {
    pub fn parse(s: &str) -> Option<Mode> {
        Some(match s {
            "rows" => Mode::Rows,
            "list" => Mode::List,
            "csv" => Mode::Csv,
            "table" => Mode::Table,
            "line" => Mode::Line,
            _ => return None,
        })
    }
}

pub struct Shell {
    db: Option<Database>,
    path: Option<PathBuf>,
    pub mode: Mode,
    /// Lines of a statement not yet ended by `;`.
    pending: String,
    pub failed: u64,
    pub quit: bool,
}

fn open(path: Option<&Path>) -> Result<Database, String> {
    let host = Box::new(System::from_env()?);
    match path {
        Some(p) => Database::open_os(p, options(), host)
            .map_err(|e| Error::Usage(format!("{}: {e}", p.display()))),
        None => Database::open_with(
            &MemVfs::new(),
            Path::new("memory.db"),
            options(),
            host,
        ),
    }
    .map_err(|e| e.to_string())
}

/// Each line of `rows` as text, `|` between values: `list` mode.
pub fn list_lines(rows: &[Vec<Value>]) -> Vec<String> {
    let cell = |v: &Value| script::plain(v).unwrap_or_default();
    rows.iter()
        .map(|r| r.iter().map(cell).collect::<Vec<_>>().join("|"))
        .collect()
}

fn csv_field(s: &str) -> String {
    if s.contains([',', '"', '\n', '\r']) {
        format!("\"{}\"", s.replace('"', "\"\""))
    } else {
        s.to_string()
    }
}

/// A header and boxed rows, as sqlite3's `.mode table` draws them.
pub fn table_lines(names: &[String], rows: &[Vec<Value>]) -> Vec<String> {
    let text = |v: &Value| script::plain(v).unwrap_or_default();
    let mut width: Vec<usize> =
        names.iter().map(|n| n.chars().count()).collect();
    for r in rows {
        for (i, v) in r.iter().enumerate().take(width.len()) {
            width[i] = width[i].max(text(v).chars().count());
        }
    }
    let rule = width
        .iter()
        .map(|w| "-".repeat(w + 2))
        .collect::<Vec<_>>()
        .join("+");
    let rule = format!("+{rule}+");
    let line = |cells: Vec<(String, bool)>| {
        let c: Vec<String> = cells
            .into_iter()
            .zip(&width)
            .map(|((s, right), w)| match right {
                true => format!(" {s:>w$} "),
                false => format!(" {s:<w$} "),
            })
            .collect();
        format!("|{}|", c.join("|"))
    };
    let mut out = vec![rule.clone()];
    out.push(line(names.iter().map(|n| (n.clone(), false)).collect()));
    out.push(rule.clone());
    for r in rows {
        let number = |v: &Value| matches!(v, Value::Int(_) | Value::Float(_));
        out.push(line(r.iter().map(|v| (text(v), number(v))).collect()));
    }
    out.push(rule);
    out
}

impl Shell {
    pub fn new(path: Option<&Path>, mode: Mode) -> Result<Shell, String> {
        Ok(Shell {
            db: Some(open(path)?),
            path: path.map(Path::to_path_buf),
            mode,
            pending: String::new(),
            failed: 0,
            quit: false,
        })
    }

    fn db(&self) -> &Database {
        self.db.as_ref().expect("open")
    }

    /// One line of input: a dot command, or part of a statement.
    pub fn feed(&mut self, line: &str, out: &mut dyn Write) {
        if self.pending.is_empty() && line.trim_start().starts_with('.') {
            if let Err(e) = self.dot(line.trim(), out) {
                eprintln!("{e}");
                self.failed += 1;
            }
            return;
        }
        self.pending.push_str(line);
        self.pending.push('\n');
        if complete(&self.pending) {
            let text = std::mem::take(&mut self.pending);
            self.run(&text, out);
        }
    }

    /// The end of input: a last statement without its `;` runs too.
    pub fn finish(&mut self, out: &mut dyn Write) {
        let text = std::mem::take(&mut self.pending);
        if !only_comments(&text) {
            self.run(&text, out);
        }
    }

    /// True while a statement is unfinished (for the `...>` prompt).
    pub fn continuing(&self) -> bool {
        !self.pending.is_empty()
    }

    /// Clears an unfinished statement (Ctrl-C on a terminal).
    pub fn cancel(&mut self) {
        self.pending.clear();
    }

    fn run(&mut self, text: &str, out: &mut dyn Write) {
        if only_comments(text) {
            return;
        }
        let db = self.db.as_ref().expect("open");
        if self.mode == Mode::Rows {
            // Exactly what `platodb sql` prints (chapter 20's function).
            let n = script::statements(db, text, false, &mut |l, err| {
                if err {
                    eprintln!("{l}");
                } else {
                    let _ = writeln!(out, "{l}");
                }
            });
            self.failed += n as u64;
            return;
        }
        let stmts = match platodb_sql::split(text) {
            Ok(s) => s.into_iter().map(|(_, t)| t.to_string()).collect(),
            Err(_) => vec![text.trim().to_string()],
        };
        for st in stmts {
            if let Err(e) = self.query(&st, out) {
                eprintln!("{e}");
                if let Some(c) = e.caret(&st) {
                    eprintln!("{c}");
                }
                self.failed += 1;
            }
        }
    }

    /// One statement in the list, csv, table or line mode.
    fn query(&self, sql: &str, out: &mut dyn Write) -> Result<(), Error> {
        let db = self.db();
        let mut st = db.prepare(Source::sql(sql))?;
        let mut rows = Vec::new();
        let mut more = st.step();
        for n in db.take_notices() {
            let _ = writeln!(out, "{n}");
        }
        while more? {
            rows.push(st.row().to_vec());
            more = st.step();
        }
        if let Some(m) = st.message() {
            let _ = writeln!(out, "{m}");
        }
        let mut names: Vec<String> =
            st.columns().iter().map(|c| c.name.clone()).collect();
        if st.is_explain() {
            names = vec!["explain".to_string()];
        }
        let lines = match self.mode {
            Mode::List => list_lines(&rows),
            Mode::Csv if names.is_empty() => Vec::new(),
            Mode::Csv => {
                let cell = |v: &Value| {
                    csv_field(&script::plain(v).unwrap_or_default())
                };
                let head = names.iter().map(|n| csv_field(n));
                let mut l = vec![head.collect::<Vec<_>>().join(",")];
                for r in &rows {
                    l.push(r.iter().map(cell).collect::<Vec<_>>().join(","));
                }
                l
            }
            Mode::Table if names.is_empty() => Vec::new(),
            Mode::Table => table_lines(&names, &rows),
            Mode::Line => {
                let w = names.iter().map(|n| n.chars().count()).max();
                let mut l = Vec::new();
                for (i, r) in rows.iter().enumerate() {
                    if i > 0 {
                        l.push(String::new());
                    }
                    for (n, v) in names.iter().zip(r) {
                        let v = script::plain(v).unwrap_or_default();
                        l.push(format!("{n:>w$} = {v}", w = w.unwrap_or(0)));
                    }
                }
                l
            }
            Mode::Rows => unreachable!("printed by script::statements"),
        };
        for l in lines {
            let _ = writeln!(out, "{l}");
        }
        Ok(())
    }

    fn dot(&mut self, line: &str, out: &mut dyn Write) -> Result<(), String> {
        let words = platodb::kv::words(line);
        let arg = |i: usize| words.get(i).map(|w| unquote(w));
        let e = |e: Error| e.to_string();
        match (words[0].as_str(), words.len()) {
            (".quit" | ".exit", 1) => self.quit = true,
            (".help", 1) => {
                let _ = writeln!(out, "{HELP}");
            }
            (".mode", 1) => {
                let _ = writeln!(
                    out,
                    "{}",
                    format!("{:?}", self.mode).to_lowercase()
                );
            }
            (".mode", 2) => {
                let m = arg(1).unwrap_or_default();
                self.mode = Mode::parse(&m).ok_or(format!(
                    "no mode {m}: rows, list, csv, table, line"
                ))?;
            }
            (".open", 2) => {
                let p = PathBuf::from(arg(1).unwrap_or_default());
                if let Some(db) = self.db.take() {
                    db.close().map_err(e)?;
                }
                // A database that does not open leaves one in memory.
                match open(Some(&p)) {
                    Ok(db) => {
                        self.db = Some(db);
                        self.path = Some(p);
                    }
                    Err(m) => {
                        self.db = Some(open(None)?);
                        self.path = None;
                        return Err(m);
                    }
                }
            }
            (".read", 2) => {
                let f = arg(1).unwrap_or_default();
                let text = std::fs::read_to_string(&f)
                    .map_err(|err| format!("{f}: {err}"))?;
                for l in text.lines() {
                    self.feed(l, out);
                    if self.quit {
                        break;
                    }
                }
                self.finish(out);
            }
            (".tables", 1) => {
                let names = dump::tables(self.db()).map_err(e)?;
                let names: Vec<&str> =
                    names.iter().map(|t| t.0.as_str()).collect();
                let _ = writeln!(out, "{}", names.join("  "));
            }
            (".schema", 1 | 2) => {
                for l in
                    dump::schema(self.db(), arg(1).as_deref()).map_err(e)?
                {
                    let _ = writeln!(out, "{l}");
                }
            }
            (".dump", 1 | 2) => {
                dump::dump(self.db(), arg(1).as_deref(), out).map_err(e)?;
            }
            (".import", 3) => {
                let (f, t) =
                    (arg(1).unwrap_or_default(), arg(2).unwrap_or_default());
                let n = dump::import_csv(self.db(), Path::new(&f), &t)?;
                let _ = writeln!(out, "imported {}", script::count(n, "row"));
            }
            (".export", 2) => {
                let Some(p) = self.path.clone() else {
                    return Err(
                        "a database in memory has no file to export".into()
                    );
                };
                let to = PathBuf::from(arg(1).unwrap_or_default());
                let c = files::export(&p, &to, options()).map_err(e)?;
                let _ = writeln!(
                    out,
                    "exported {} ({} bytes) to {}",
                    script::count(c.pages as u64, "page"),
                    c.bytes,
                    to.display()
                );
            }
            (".kv", n) if n >= 2 => {
                let o = script::command(self.db(), &words[1..], &|_| None)
                    .map_err(e)?;
                for l in &o.lines {
                    let _ = writeln!(out, "{l}");
                }
                if let Some(s) = o.stats {
                    let _ = writeln!(out, "{}", script::counts_line(&s, None));
                }
            }
            _ => {
                return Err(format!(
                    "unknown or wrong command: {line} (.help)"
                ));
            }
        }
        Ok(())
    }

    pub fn close(mut self) -> Result<(), String> {
        match self.db.take() {
            Some(db) => db.close().map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }
}

fn unquote(w: &str) -> String {
    match w.strip_prefix('\'').and_then(|w| w.strip_suffix('\'')) {
        Some(inner) => inner.replace("''", "'"),
        None => w.to_string(),
    }
}

/// Text with nothing but blanks and `--` comments.
fn only_comments(text: &str) -> bool {
    text.lines()
        .map(str::trim)
        .all(|l| l.is_empty() || l.starts_with("--"))
}

/// A statement is complete when its last line ends with `;` outside
/// quotes: the lexer splits it without an error.
fn complete(text: &str) -> bool {
    if only_comments(text) {
        return true;
    }
    let last = text
        .lines()
        .map(str::trim)
        .rfind(|l| !l.is_empty() && !l.starts_with("--"))
        .unwrap_or("");
    last.ends_with(';') && platodb_sql::split(text).is_ok()
}

/// The history file: PLATODB_HISTORY, or .platodb_history in the home
/// folder (HOME, or USERPROFILE on Windows).
fn history() -> Option<PathBuf> {
    if let Ok(p) = std::env::var("PLATODB_HISTORY") {
        return Some(PathBuf::from(p));
    }
    let home =
        std::env::var_os("HOME").or_else(|| std::env::var_os("USERPROFILE"))?;
    Some(Path::new(&home).join(".platodb_history"))
}

pub fn run(args: &[String]) -> Result<(), String> {
    let terminal = std::io::stdin().is_terminal();
    let mut mode = if terminal { Mode::Table } else { Mode::Rows };
    let mut path = None;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        match a.as_str() {
            "--mode" => {
                let m = it.next().ok_or("--mode needs a mode")?;
                mode = Mode::parse(m).ok_or(format!("no mode {m}"))?;
            }
            p if path.is_none() => path = Some(PathBuf::from(p)),
            _ => return Err("usage: platodb shell [--mode MODE] [FILE]".into()),
        }
    }
    let mut shell = Shell::new(path.as_deref(), mode)?;
    let stdout = std::io::stdout();
    let mut out = stdout.lock();
    if terminal {
        interactive(&mut shell, &mut out, path.as_deref())?;
    } else {
        for line in std::io::stdin().lock().lines() {
            let line = line.map_err(|e| format!("standard input: {e}"))?;
            shell.feed(&line, &mut out);
            if shell.quit {
                break;
            }
        }
        if !shell.quit {
            shell.finish(&mut out);
        }
    }
    let failed = shell.failed;
    shell.close()?;
    match failed {
        0 => Ok(()),
        n => Err(format!("{} failed", script::count(n, "command"))),
    }
}

/// The terminal: rustyline reads each line with editing (arrows, Home,
/// End, Ctrl-R to search the history) and keeps the history file.
fn interactive(
    shell: &mut Shell,
    out: &mut dyn Write,
    path: Option<&Path>,
) -> Result<(), String> {
    use rustyline::error::ReadlineError;
    let mut rl = rustyline::DefaultEditor::new().map_err(|e| e.to_string())?;
    let file = history();
    if let Some(f) = &file {
        let _ = rl.load_history(f);
    }
    let what = match path {
        Some(p) => p.display().to_string(),
        None => "a database in memory".to_string(),
    };
    let _ = writeln!(
        out,
        "platodb {} shell on {what}. .help for commands, .quit to leave.",
        env!("CARGO_PKG_VERSION")
    );
    while !shell.quit {
        let prompt = if shell.continuing() {
            "   ...> "
        } else {
            "platodb> "
        };
        match rl.readline(prompt) {
            Ok(line) => {
                if !line.trim().is_empty() {
                    let _ = rl.add_history_entry(line.as_str());
                }
                shell.feed(&line, out);
            }
            Err(ReadlineError::Interrupted) => shell.cancel(),
            Err(ReadlineError::Eof) => break,
            Err(e) => return Err(e.to_string()),
        }
    }
    shell.finish(out);
    if let Some(f) = &file {
        let _ = rl.save_history(f);
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn statements_end_at_a_semicolon_outside_quotes() {
        assert!(complete("SELECT 1;\n"));
        assert!(!complete("SELECT 'a;\n"));
        assert!(complete("SELECT 'a;\nb';\n"));
        assert!(!complete("SELECT 1\n"));
        assert!(complete("-- just a comment\n"));
    }

    #[test]
    fn modes_print_like_sqlite3() {
        let rows = vec![
            vec![Value::Int(4242), Value::Text("Ada, the first".into())],
            vec![Value::Int(7), Value::Null],
        ];
        assert_eq!(list_lines(&rows), ["4242|Ada, the first", "7|"]);
        let names = ["id".to_string(), "name".to_string()];
        assert_eq!(
            table_lines(&names, &rows),
            [
                "+------+----------------+",
                "| id   | name           |",
                "+------+----------------+",
                "| 4242 | Ada, the first |",
                "|    7 |                |",
                "+------+----------------+",
            ]
        );
        assert_eq!(csv_field("Ada, the first"), "\"Ada, the first\"");
    }

    #[test]
    fn a_session_in_memory() {
        let mut sh = Shell::new(None, Mode::List).unwrap();
        let mut out = Vec::new();
        for l in [
            "CREATE TABLE t (id int, s text,",
            "  PRIMARY KEY (id));",
            "INSERT INTO t VALUES (1, 'one'), (2, 'two');",
            ".tables",
            "SELECT * FROM t WHERE id = 2;",
            ".mode line",
            "SELECT * FROM t WHERE id = 1;",
        ] {
            sh.feed(l, &mut out);
        }
        assert_eq!(
            String::from_utf8(out).unwrap(),
            "created table t (int) -> (text)\nt\n2|two\nid = 1\n s = one\n"
        );
        assert_eq!(sh.failed, 0);
    }
}
