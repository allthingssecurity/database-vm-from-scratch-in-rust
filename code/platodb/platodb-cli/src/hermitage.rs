//! `platodb debug hermitage DIR [sqlite=PATH] [only=NAME]`: the isolation
//! tests of Martin Kleppmann's Hermitage (github.com/ept/hermitage), at
//! the key-value level, run as two or three separate processes on one
//! file (chapter 7). Each test starts from keys 1 = 10 and 2 = 20 and
//! sends its steps in a fixed order, one at a time, waiting for each
//! answer: the transcript is the same on every run. Hermitage's sessions
//! block where a lock is taken; ours get "database is locked" at once
//! (busy timeout 0), and the test then repeats the step after the other
//! session commits, which is where a blocked step would have resumed.
//!
//! With `sqlite=PATH`, the same steps go to two `sqlite3` shells (WAL
//! mode, a table `test(id, value)`), translated to SQL.

use platodb_format::{Value, key, row};
use platodb_store::{Connection, Options, OsVfs};
use std::io::{BufRead, BufReader, Write};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, Stdio};

/// One test: its steps as (session, command), and what counts as the
/// anomaly, given every step's answer and the final contents.
struct Test {
    name: &'static str,
    what: &'static str,
    steps: &'static [(usize, &'static str)],
    anomaly: Option<fn(&[String], &str) -> bool>,
}

fn has(s: &str, part: &str) -> bool {
    s.split(", ").any(|x| x == part)
}

const TESTS: &[Test] = &[
    Test {
        name: "G0",
        what: "write cycles (dirty write)",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "put 1 11"),
            (2, "put 1 12"),
            (1, "put 2 21"),
            (1, "commit"),
            (2, "put 1 12"),
            (2, "put 2 22"),
            (2, "commit"),
        ],
        // T2's value of 1 with T1's value of 2: the writes interleaved.
        anomaly: Some(|_, fin| has(fin, "1 = 12") && has(fin, "2 = 21")),
    },
    Test {
        name: "G1a",
        what: "aborted reads (dirty read)",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "put 1 101"),
            (2, "scan"),
            (1, "rollback"),
            (2, "scan"),
            (2, "commit"),
        ],
        anomaly: Some(|o, _| o.iter().any(|s| has(s, "1 = 101"))),
    },
    Test {
        name: "G1b",
        what: "intermediate reads (dirty read)",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "put 1 101"),
            (2, "scan"),
            (1, "put 1 11"),
            (1, "commit"),
            (2, "scan"),
            (2, "commit"),
        ],
        anomaly: Some(|o, _| o.iter().any(|s| has(s, "1 = 101"))),
    },
    Test {
        name: "G1c",
        what: "circular information flow (dirty read)",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "put 1 11"),
            (2, "put 2 22"),
            (1, "get 2"),
            (2, "get 1"),
            (1, "commit"),
            (2, "commit"),
        ],
        // Each saw the other's write: T1 before T2 and T2 before T1.
        anomaly: Some(|o, _| o[4] == "2 = 22" && o[5] == "1 = 11"),
    },
    Test {
        name: "OTV",
        what: "observed transaction vanishes",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (3, "begin"),
            (1, "put 1 11"),
            (1, "put 2 19"),
            (2, "put 1 12"),
            (1, "commit"),
            (3, "get 1"),
            (2, "put 1 12"),
            (2, "put 2 18"),
            (3, "get 2"),
            (2, "commit"),
            (3, "get 2"),
            (3, "get 1"),
            (3, "commit"),
        ],
        // T3 saw T1's 1 = 11, then T2's 2 = 18: T1's write vanished.
        anomaly: Some(|o, _| {
            o[7] == "1 = 11" && (o[10] == "2 = 18" || o[12] == "2 = 18")
        }),
    },
    Test {
        name: "PMP",
        what: "predicate-many-preceders (phantom)",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "scan mod=3"),
            (2, "put 3 30"),
            (2, "commit"),
            (1, "scan mod=3"),
            (1, "commit"),
        ],
        anomaly: Some(|o, _| has(&o[5], "3 = 30")),
    },
    Test {
        name: "P4",
        what: "lost update",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "get 1"),
            (2, "get 1"),
            (1, "put 1 11"),
            (2, "put 1 11"),
            (1, "commit"),
            (2, "put 1 11"),
            (2, "commit"),
        ],
        // T2 wrote over T1's commit from a read that predates it.
        anomaly: Some(|o, _| o[7] == "ok"),
    },
    Test {
        name: "G-single",
        what: "single anti-dependency cycle (read skew)",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "get 1"),
            (2, "get 1"),
            (2, "get 2"),
            (2, "put 1 12"),
            (2, "put 2 18"),
            (2, "commit"),
            (1, "get 2"),
            (1, "commit"),
        ],
        anomaly: Some(|o, _| o[2] == "1 = 10" && o[8] == "2 = 18"),
    },
    Test {
        name: "G2-item",
        what: "item anti-dependency cycles (write skew)",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "get 1"),
            (1, "get 2"),
            (2, "get 1"),
            (2, "get 2"),
            (1, "put 1 11"),
            (2, "put 2 21"),
            (1, "commit"),
            (2, "put 2 21"),
            (2, "commit"),
        ],
        anomaly: Some(|_, fin| has(fin, "1 = 11") && has(fin, "2 = 21")),
    },
    Test {
        name: "G2",
        what: "anti-dependency cycles (predicate write skew)",
        steps: &[
            (1, "begin"),
            (2, "begin"),
            (1, "scan mod=3"),
            (2, "scan mod=3"),
            (1, "put 3 30"),
            (2, "put 4 42"),
            (1, "commit"),
            (2, "put 4 42"),
            (2, "commit"),
        ],
        anomaly: Some(|_, fin| has(fin, "3 = 30") && has(fin, "4 = 42")),
    },
    Test {
        name: "reader",
        what: "a long reader and a checkpoint (not an anomaly test)",
        steps: &[
            (2, "put 1 11"),
            (1, "begin"),
            (1, "get 1"),
            (2, "put 1 12"),
            (2, "put 1 13"),
            (2, "checkpoint"),
            (1, "get 1"),
            (1, "state"),
            (1, "commit"),
            (2, "checkpoint"),
            (1, "get 1"),
        ],
        anomaly: None,
    },
];

/// One session: a child process and a pipe that carries both its
/// standard output and its errors, so they arrive in order.
struct Session {
    child: Child,
    input: ChildStdin,
    output: BufReader<std::io::PipeReader>,
    sqlite: bool,
}

#[derive(Clone)]
enum Backend {
    Platodb,
    Sqlite(String),
}

impl Session {
    fn start(b: &Backend, db: &Path) -> Result<Session, String> {
        let e = |e: std::io::Error| e.to_string();
        let (reader, writer) = std::io::pipe().map_err(e)?;
        let mut cmd = match b {
            Backend::Platodb => {
                let mut c = Command::new(std::env::current_exe().map_err(e)?);
                c.arg("session").arg(db).arg("busy=0");
                c
            }
            Backend::Sqlite(exe) => {
                let mut c = Command::new(exe);
                c.arg(db);
                c
            }
        };
        let mut child = cmd
            .stdin(Stdio::piped())
            .stdout(writer.try_clone().map_err(e)?)
            .stderr(writer)
            .spawn()
            .map_err(|x| format!("cannot start a session: {x}"))?;
        drop(cmd); // closes our copies of the pipe's writing end
        let input = child.stdin.take().expect("piped");
        Ok(Session {
            child,
            input,
            output: BufReader::new(reader),
            sqlite: matches!(b, Backend::Sqlite(_)),
        })
    }

    fn line(&mut self) -> Result<String, String> {
        let mut s = String::new();
        if self.output.read_line(&mut s).map_err(|e| e.to_string())? == 0 {
            return Err("the session ended".into());
        }
        Ok(s.trim_end().to_string())
    }

    fn send(&mut self, cmd: &str) -> Result<String, String> {
        if !self.sqlite {
            writeln!(self.input, "{cmd}").map_err(|e| e.to_string())?;
            return self.line();
        }
        let Some(sql) = to_sql(cmd) else {
            return Ok("(no such command in SQLite)".into());
        };
        writeln!(self.input, "{sql}\n.print ---").map_err(|e| e.to_string())?;
        let mut lines = Vec::new();
        loop {
            let l = self.line()?;
            if l == "---" {
                break;
            }
            lines.push(l);
        }
        Ok(from_sqlite(cmd, &lines))
    }

    fn end(self) -> Result<(), String> {
        // The rest of the session, its input among it, is dropped at the
        // end of this block: the closed input ends the child.
        let mut child = {
            let s = self;
            s.child
        };
        child.wait().map_err(|e| e.to_string())?;
        Ok(())
    }
}

fn to_sql(cmd: &str) -> Option<String> {
    let w: Vec<&str> = cmd.split_whitespace().collect();
    let row = "SELECT id || ' = ' || value FROM test";
    Some(match w[..] {
        ["begin"] => "BEGIN;".into(),
        ["begin", "write"] => "BEGIN IMMEDIATE;".into(),
        ["commit"] => "COMMIT;".into(),
        ["rollback"] => "ROLLBACK;".into(),
        ["get", k] => format!("{row} WHERE id = {k};"),
        ["put", k, v] => format!(
            "INSERT INTO test VALUES ({k}, {v}) \
             ON CONFLICT (id) DO UPDATE SET value = excluded.value;"
        ),
        ["del", k] => format!("DELETE FROM test WHERE id = {k};"),
        ["scan"] => format!("{row} ORDER BY id;"),
        ["scan", "mod=3"] => format!("{row} WHERE value % 3 = 0 ORDER BY id;"),
        ["checkpoint"] => "PRAGMA wal_checkpoint;".into(),
        _ => return None,
    })
}

/// The shell's answer in the session's words: "ok", "1 = 10", "(none)",
/// "error: ...".
fn from_sqlite(cmd: &str, lines: &[String]) -> String {
    if let Some(l) = lines.iter().find(|l| l.contains("rror")) {
        let msg = l.split_once(": ").map_or(l.as_str(), |(_, m)| m);
        return format!("error: {msg}");
    }
    if cmd == "checkpoint" {
        return format!("busy|log|checkpointed = {}", lines.join(" "));
    }
    if cmd.starts_with("get ") && lines.is_empty() {
        return format!("{}: none", &cmd[4..]);
    }
    if cmd.starts_with("scan") {
        return if lines.is_empty() {
            "(none)".into()
        } else {
            lines.join(", ")
        };
    }
    if lines.is_empty() {
        "ok".into()
    } else {
        lines.join(", ")
    }
}

fn setup(b: &Backend, db: &Path) -> Result<(), String> {
    for suffix in ["", "-wal", "-shm"] {
        let mut p = db.as_os_str().to_owned();
        p.push(suffix);
        let _ = std::fs::remove_file(PathBuf::from(p));
    }
    let e = |e: platodb_store::StoreError| e.to_string();
    match b {
        Backend::Platodb => {
            let mut c = Connection::create(&OsVfs, db, Options::default())
                .map_err(e)?;
            for (k, v) in [(1, 10), (2, 20)] {
                let k = key::encode(&[Value::Int(k)]);
                c.put(&k, &row::encode(&[Value::Int(v)])).map_err(e)?;
            }
            c.close().map_err(e)
        }
        Backend::Sqlite(exe) => {
            let out = Command::new(exe)
                .arg(db)
                .arg(
                    "PRAGMA journal_mode=WAL; CREATE TABLE test \
                     (id INTEGER PRIMARY KEY, value INT); \
                     INSERT INTO test VALUES (1, 10), (2, 20);",
                )
                .output()
                .map_err(|x| x.to_string())?;
            if !out.status.success() {
                return Err(String::from_utf8_lossy(&out.stderr).into());
            }
            Ok(())
        }
    }
}

/// The contents after the test, read by a new session.
fn contents(b: &Backend, db: &Path) -> Result<String, String> {
    let mut s = Session::start(b, db)?;
    let all = s.send("scan")?;
    s.end()?;
    Ok(all)
}

fn run_test(t: &Test, b: &Backend, dir: &Path) -> Result<String, String> {
    let db = dir.join(match b {
        Backend::Platodb => "hermitage.db",
        Backend::Sqlite(_) => "hermitage-sqlite.db",
    });
    setup(b, &db)?;
    let n = t.steps.iter().map(|s| s.0).max().unwrap_or(1);
    let mut sessions = (0..n)
        .map(|_| Session::start(b, &db))
        .collect::<Result<Vec<_>, _>>()?;
    let mut outs = Vec::new();
    for &(who, cmd) in t.steps {
        let out = sessions[who - 1].send(cmd)?;
        println!("  T{who}> {cmd:<12} {out}");
        outs.push(out);
    }
    for s in sessions {
        s.end()?;
    }
    let fin = contents(b, &db)?;
    println!("  final: {fin}");
    Ok(match t.anomaly {
        None => "-".into(),
        Some(f) if f(&outs, &fin) => "ANOMALY".into(),
        Some(_) => "prevented".into(),
    })
}

pub fn run(args: &[String]) -> Result<(), String> {
    let [dir, rest @ ..] = args else {
        return Err("usage: platodb debug hermitage DIR [sqlite=PATH]".into());
    };
    let mut backends = vec![Backend::Platodb];
    let mut only = None;
    for a in rest {
        match a.split_once('=') {
            Some(("sqlite", p)) => backends.push(Backend::Sqlite(p.into())),
            Some(("only", name)) => only = Some(name.to_string()),
            _ => return Err(format!("unknown setting '{a}'")),
        }
    }
    let dir = Path::new(dir);
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
    let mut table = Vec::new();
    for t in TESTS {
        if only.as_ref().is_some_and(|o| o != t.name) {
            continue;
        }
        let mut row = vec![t.name.to_string()];
        for b in &backends {
            let who = match b {
                Backend::Platodb => "platodb",
                Backend::Sqlite(_) => "sqlite",
            };
            println!("== {} {}: {}", who, t.name, t.what);
            row.push(run_test(t, b, dir)?);
        }
        table.push(row);
    }
    let head = if backends.len() > 1 {
        "platodb    sqlite"
    } else {
        "platodb"
    };
    println!("== summary\ntest       {head}");
    for r in table {
        let cells: Vec<String> =
            r[1..].iter().map(|c| format!("{c:<10}")).collect();
        println!("{:<10} {}", r[0], cells.join(" ").trim_end());
    }
    Ok(())
}
