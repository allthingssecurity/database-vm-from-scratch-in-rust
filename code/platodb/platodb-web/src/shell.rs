//! The requests a page's worker sends to platodb, as text, and what
//! platodb answers. One request is one call across the boundary: a verb
//! on the first line, its text after it.
//!
//! ```text
//! open NAME [sync=MODE] [frames=N] [now=ts:N] [seed=N]
//!                      open (or create) the database NAME
//! sql [pages]          SQL statements, one or more, on the next lines:
//!                      what `platodb sql NAME` prints
//! kv WORDS...          one command of the text form (`get sessions 'x'`)
//! txn                  requests on the next lines, one a line (`sql
//!                      STATEMENT` or a key-value request), linked into
//!                      one transaction (chapter 18)
//! check                what `platodb check NAME` prints
//! close                close the database: a checkpoint if it wrote
//! ```
//!
//! The answer starts with `0` (done) or `1` (failed) and a newline; the
//! lines after it are what the request printed. The shell knows nothing
//! about browsers: it gets its `Vfs` and its host from the caller, so
//! the tests run it natively on files in memory.

use platodb::{Database, Host, Options, SyncMode, script};
use platodb_store::Vfs;
use std::path::Path;

/// Makes the host of a database opened with these `now` and `seed`
/// (spec 13.2): the browser's clock and randomness where they are None.
pub type HostMaker = dyn Fn(Option<i64>, Option<u64>) -> Box<dyn Host>;

/// What `open` was asked for, kept for `check`, which closes the
/// database and opens it again.
#[derive(Clone)]
struct Opened {
    name: String,
    opts: Options,
    now: Option<i64>,
    seed: Option<u64>,
}

pub struct Shell {
    vfs: Box<dyn Vfs>,
    host: Box<HostMaker>,
    db: Option<(Database, Opened)>,
}

/// What a request printed, and whether it failed.
pub struct Answer {
    pub failed: bool,
    pub lines: Vec<String>,
}

impl Answer {
    /// The answer as it crosses the boundary: `0` or `1`, then the lines.
    pub fn text(&self) -> String {
        let mut s = String::from(if self.failed { "1\n" } else { "0\n" });
        for l in &self.lines {
            s.push_str(l);
            s.push('\n');
        }
        s
    }
}

impl Shell {
    pub fn new(vfs: Box<dyn Vfs>, host: Box<HostMaker>) -> Shell {
        Shell {
            vfs,
            host,
            db: None,
        }
    }

    /// Runs one request. Nothing in it panics on what the page sends: a
    /// request it does not know is an answer that says so.
    pub fn request(&mut self, text: &str) -> Answer {
        let (head, body) = text.split_once('\n').unwrap_or((text, ""));
        let words = platodb::kv::words(head);
        let mut lines = Vec::new();
        let r = match words.first().map(String::as_str) {
            Some("open") => self.open(&words[1..], &mut lines),
            Some("close") => self.close(),
            Some("sql") => self.sql(body, words.get(1), &mut lines),
            Some("kv") => self.kv(&words[1..], &mut lines),
            Some("txn") => self.txn(body, &mut lines),
            Some("check") => self.check(&mut lines),
            _ => Err(format!("unknown request: {head}")),
        };
        if let Err(e) = r {
            lines.push(e);
            return Answer {
                failed: true,
                lines,
            };
        }
        Answer {
            failed: false,
            lines,
        }
    }

    fn db(&self) -> Result<&Database, String> {
        match &self.db {
            Some((db, _)) => Ok(db),
            None => Err("no database is open".into()),
        }
    }

    fn open(
        &mut self,
        args: &[String],
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        let [name, opts @ ..] = args else {
            return Err("usage: open NAME [sync=MODE] [frames=N] ...".into());
        };
        if self.db.is_some() {
            return Err("a database is open: close it first".into());
        }
        let mut o = Opened {
            name: name.clone(),
            opts: Options::default(),
            now: None,
            seed: None,
        };
        for a in opts {
            let bad = || format!("open: bad option {a}");
            match a.split_once('=') {
                Some(("sync", m)) => {
                    o.opts.sync = SyncMode::parse(m).ok_or_else(bad)?;
                }
                Some(("frames", n)) => {
                    o.opts.frames = n.parse().map_err(|_| bad())?;
                }
                Some(("now", t)) => {
                    let v = platodb_format::literal::parse_value(t)?;
                    match v {
                        platodb::Value::Timestamp(t) => o.now = Some(t),
                        _ => return Err(bad()),
                    }
                }
                Some(("seed", n)) => {
                    o.seed = Some(n.parse().map_err(|_| bad())?);
                }
                _ => return Err(bad()),
            }
        }
        // What recovery found, before the database opens: the same scan
        // it is about to make (spec 4.10).
        let path = Path::new(&o.name);
        if let Ok(p) = platodb_store::Pager::open(&*self.vfs, path, o.opts) {
            lines.push(format!("{name}: wal {}", script::wal_line(&p)));
            p.close().map_err(|e| e.to_string())?;
        }
        let db =
            Database::open_with(&*self.vfs, path, o.opts, self.host_for(&o))
                .map_err(|e| format!("{name}: {e}"))?;
        lines.push(format!("opened {name}, sync {}", o.opts.sync.name()));
        self.db = Some((db, o));
        Ok(())
    }

    fn host_for(&self, o: &Opened) -> Box<dyn Host> {
        (self.host)(o.now, o.seed)
    }

    fn close(&mut self) -> Result<(), String> {
        match self.db.take() {
            Some((db, _)) => db.close().map_err(|e| e.to_string()),
            None => Ok(()),
        }
    }

    fn sql(
        &self,
        text: &str,
        flag: Option<&String>,
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        let db = self.db()?;
        let pages = flag.is_some_and(|f| f == "pages");
        let failed = script::statements(db, text, pages, &mut |l, _| {
            lines.push(l.to_string());
        });
        match failed {
            0 => Ok(()),
            n => {
                Err(format!("{} failed", script::count(n as u64, "statement")))
            }
        }
    }

    fn kv(
        &self,
        words: &[String],
        lines: &mut Vec<String>,
    ) -> Result<(), String> {
        let db = self.db()?;
        let out =
            script::command(db, words, &|_| None).map_err(|e| e.to_string())?;
        lines.extend(out.lines);
        if let Some(s) = out.stats {
            lines.push(script::counts_line(&s, None));
        }
        Ok(())
    }

    fn txn(&self, body: &str, lines: &mut Vec<String>) -> Result<(), String> {
        let db = self.db()?;
        let reqs: Vec<Vec<String>> = body
            .lines()
            .map(str::trim)
            .filter(|l| !l.is_empty() && !l.starts_with("--"))
            .map(platodb::kv::words)
            .collect();
        let mut out = script::Out::default();
        let r = script::txn(db, &reqs, &mut out);
        lines.extend(out.lines);
        // What `platodb txn` prints for the same requests.
        let n = script::count(reqs.len() as u64, "request");
        if let Err(e) = r {
            lines.push(e.to_string());
            return Err(format!("rolled back: none of the {n} was written"));
        }
        let s = out.stats.unwrap_or_default();
        lines.push(format!(
            "committed {n} as one transaction: {}, {}",
            script::count(s.changes, "change"),
            script::count(s.steps, "instruction")
        ));
        Ok(())
    }

    /// `platodb check` needs the file to itself: the database is closed,
    /// checked and opened again.
    fn check(&mut self, lines: &mut Vec<String>) -> Result<(), String> {
        let Some((db, o)) = self.db.take() else {
            return Err("no database is open".into());
        };
        db.close().map_err(|e| e.to_string())?;
        let path = Path::new(&o.name);
        let r = script::check(
            &*self.vfs,
            path,
            &o.name,
            o.opts,
            self.host_for(&o),
            &mut |l| lines.push(l.to_string()),
        );
        let db =
            Database::open_with(&*self.vfs, path, o.opts, self.host_for(&o))
                .map_err(|e| format!("{}: {e}", o.name))?;
        self.db = Some((db, o));
        r
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use platodb::Fixed;
    use platodb_store::MemVfs;

    fn shell(vfs: &MemVfs) -> Shell {
        Shell::new(
            Box::new(vfs.clone()),
            Box::new(|now, seed| {
                Box::new(Fixed {
                    now: now.unwrap_or(0),
                    seed: seed.unwrap_or(1),
                    fuel: 100_000_000,
                })
            }),
        )
    }

    fn ask(sh: &mut Shell, req: &str) -> String {
        sh.request(req).text()
    }

    #[test]
    fn a_database_lives_through_close_and_open() {
        let vfs = MemVfs::new();
        let mut sh = shell(&vfs);
        assert_eq!(ask(&mut sh, "open t.db"), "0\nopened t.db, sync full\n");
        let a = ask(
            &mut sh,
            "sql\nCREATE TABLE t (id int PRIMARY KEY, v text);\n\
             INSERT INTO t VALUES (1, 'a'), (2, 'b')",
        );
        assert_eq!(
            a,
            "0\ncreated table t (int) -> (text)\n\
             0 rows, 2 changes, 13 instructions\n"
        );
        assert_eq!(ask(&mut sh, "close"), "0\n");
        let a = ask(&mut sh, "open t.db");
        assert!(a.starts_with("0\nt.db: wal empty"), "{a}");
        let a = ask(&mut sh, "sql pages\nSELECT v FROM t WHERE id = 2");
        assert!(a.starts_with("0\ncolumns: v text\n('b')\n1 row"), "{a}");
        assert!(a.ends_with("page fetches\n"), "{a}");
        let a = ask(&mut sh, "check");
        assert!(a.starts_with("0\nt.db: wal"), "{a}");
        assert!(a.contains("t.db: ok, 3 keys"), "{a}");
    }

    #[test]
    fn errors_are_answers_not_panics() {
        let vfs = MemVfs::new();
        let mut sh = shell(&vfs);
        assert_eq!(ask(&mut sh, "sql\nSELECT 1"), "1\nno database is open\n");
        assert_eq!(
            ask(&mut sh, "frobnicate"),
            "1\nunknown request: frobnicate\n"
        );
        assert_eq!(
            ask(&mut sh, "open"),
            "1\nusage: open NAME [sync=MODE] [frames=N] ...\n"
        );
        assert_eq!(
            ask(&mut sh, "open a.db sync=maybe"),
            "1\nopen: bad option sync=maybe\n"
        );
        ask(&mut sh, "open a.db");
        let a = ask(&mut sh, "sql\nSELEC 1");
        assert!(a.starts_with("1\n"), "{a}");
        assert!(a.ends_with("1 statement failed\n"), "{a}");
    }

    #[test]
    fn kv_and_linked_transactions() {
        let vfs = MemVfs::new();
        let mut sh = shell(&vfs);
        ask(&mut sh, "open k.db");
        let a = ask(&mut sh, "kv create sessions key=text value=int");
        assert_eq!(a, "0\ncreated sessions (text) -> (int)\n");
        ask(
            &mut sh,
            "sql\nCREATE TABLE u (id int PRIMARY KEY, name text)",
        );
        let a = ask(
            &mut sh,
            "txn\nsql INSERT INTO u VALUES (7, 'Ana')\nput sessions 'tok' 7",
        );
        assert!(
            a.starts_with("0\ncommitted 2 requests as one transaction: 2"),
            "{a}"
        );
        let a = ask(&mut sh, "kv get sessions 'tok'");
        assert!(a.starts_with("0\n(7)\n1 row, 0 changes"), "{a}");
        // A failing part leaves nothing behind (chapter 18).
        let a = ask(
            &mut sh,
            "txn\nsql INSERT INTO u VALUES (8, 'Bo')\n\
             sql INSERT INTO u VALUES (7, 'again')",
        );
        assert!(a.starts_with("1\n"), "{a}");
        assert!(a.ends_with("none of the 2 requests was written\n"), "{a}");
        let a = ask(&mut sh, "sql\nSELECT count(*) FROM u");
        assert!(a.contains("(1)\n"), "{a}");
    }
}
