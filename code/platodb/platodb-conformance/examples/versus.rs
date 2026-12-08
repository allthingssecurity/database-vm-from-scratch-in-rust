//! Chapter 24: differential testing. The same random databases and
//! queries (`sqlgen`, portable mode) go to platodb and to SQLite 3.54.1
//! (rusqlite with the bundled amalgamation), and, with `pg=CONNINFO`, to
//! PostgreSQL through `psql`; the answers must be the same, as multisets
//! of rows, or in order for a query with ORDER BY.
//!
//! Values are compared as SQL values, not as types: SQLite has no bool
//! (true is 1) and gives 2.0 where platodb gives 2 for some sums, so
//! numbers are compared by value (to ten significant digits) and a
//! bool is 1 or 0.
//!
//! `cargo run --release -p platodb-conformance --example versus N SEED
//! [pg=postgresql://...]`
#[cfg(not(target_family = "wasm"))]
mod run {
    use platodb::{Database, Source};
    use platodb_conformance::sqlgen::{Gen, Query, open};
    use platodb_format::Value;
    use std::collections::BTreeMap;
    use std::fmt::Write as _;

    /// A value as all three databases can agree on it.
    fn norm(v: &Value) -> String {
        match v {
            Value::Null => "NULL".into(),
            Value::Bool(b) => (*b as i64).to_string(),
            Value::Int(i) => i.to_string(),
            Value::Float(f) => num(*f),
            Value::Text(s) => format!("'{s}'"),
            other => format!("{other:?}"),
        }
    }

    fn num(f: f64) -> String {
        if f.fract() == 0.0 && f.abs() < 1e15 {
            (f as i64).to_string()
        } else {
            format!("{f:.9e}")
        }
    }

    fn sqlite_norm(v: rusqlite::types::ValueRef<'_>) -> String {
        use rusqlite::types::ValueRef::*;
        match v {
            Null => "NULL".into(),
            Integer(i) => i.to_string(),
            Real(f) => num(f),
            Text(t) => format!("'{}'", String::from_utf8_lossy(t)),
            Blob(b) => format!("{b:?}"),
        }
    }

    /// What one database answered: rows as text, or an error.
    type Answer = Result<Vec<String>, String>;

    fn platodb(
        db: &Database,
        sql: &str,
    ) -> (Answer, Vec<platodb_vm::program::Type>) {
        let code = |e: platodb::Error| e.code().unwrap_or("XX000").to_string();
        let mut st = match db.prepare(Source::sql(sql)) {
            Ok(st) => st,
            Err(e) => return (Err(code(e)), Vec::new()),
        };
        let types = st.columns().iter().map(|c| c.ty).collect();
        let mut rows = Vec::new();
        loop {
            match st.step() {
                Ok(true) => {
                    let r: Vec<String> = st.row().iter().map(norm).collect();
                    rows.push(r.join("|"));
                }
                Ok(false) => break,
                Err(e) => return (Err(code(e)), types),
            }
        }
        (Ok(rows), types)
    }

    fn sqlite(c: &rusqlite::Connection, sql: &str) -> Answer {
        let mut st = c.prepare(sql).map_err(|e| e.to_string())?;
        let n = st.column_count();
        let mut rows = st.query([]).map_err(|e| e.to_string())?;
        let mut out = Vec::new();
        while let Some(r) = rows.next().map_err(|e| e.to_string())? {
            let vals: Vec<String> = (0..n)
                .map(|i| sqlite_norm(r.get_ref(i).expect("column")))
                .collect();
            out.push(vals.join("|"));
        }
        Ok(out)
    }

    /// The statements whose answers are compared, for one query: the
    /// query as it is, and sorted with a LIMIT.
    fn statements(q: &Query) -> Vec<(String, bool)> {
        let mut v = vec![(q.select(None), false)];
        if q.agg.is_none() {
            v.push((q.ordered(Some(q.limit)), true));
        }
        v
    }

    fn same(a: &Answer, b: &Answer, ordered: bool) -> bool {
        match (a, b) {
            (Ok(x), Ok(y)) if ordered => x == y,
            (Ok(x), Ok(y)) => {
                let (mut x, mut y) = (x.clone(), y.clone());
                x.sort();
                y.sort();
                x == y
            }
            (Err(_), Err(_)) => true,
            _ => false,
        }
    }

    /// A PostgreSQL value in psql's unaligned output, read with the type
    /// platodb gave the column.
    fn pg_norm(field: &str, ty: Option<&platodb_vm::program::Type>) -> String {
        use platodb_vm::program::Type;
        match (field, ty) {
            ("NULL", _) => "NULL".into(),
            (_, Some(Type::Text)) => format!("'{field}'"),
            ("t", Some(Type::Bool)) => "1".into(),
            ("f", Some(Type::Bool)) => "0".into(),
            _ => match field.parse::<i64>() {
                Ok(i) => i.to_string(),
                Err(_) => match field.parse::<f64>() {
                    Ok(f) => num(f),
                    Err(_) => format!("'{field}'"),
                },
            },
        }
    }

    struct Case {
        sql: String,
        ordered: bool,
        types: Vec<platodb_vm::program::Type>,
        platodb: Answer,
        what: String,
    }

    pub fn main() {
        let args: Vec<String> = std::env::args().skip(1).collect();
        let n: u64 = args.first().and_then(|a| a.parse().ok()).unwrap_or(1000);
        let seed: u64 = args.get(1).and_then(|a| a.parse().ok()).unwrap_or(24);
        let pg = args.iter().find_map(|a| a.strip_prefix("pg="));
        let lite = rusqlite::Connection::open_in_memory().expect("sqlite");
        let v: String = lite
            .query_row("SELECT sqlite_version()", [], |r| r.get(0))
            .expect("version");
        println!("platodb against SQLite {v}: seed {seed}, {n} queries");
        let mut g = Gen::new(seed, true);
        let (mut dbs, mut done, mut compared) = (0, 0u64, 0u64);
        let mut differ: Vec<String> = Vec::new();
        let mut pg_script = String::new();
        let mut cases: Vec<Case> = Vec::new();
        while done < n {
            let s = g.schema();
            dbs += 1;
            let (db, errors) = open(&s.setup);
            let lite = rusqlite::Connection::open_in_memory().expect("sqlite");
            lite.execute_batch("PRAGMA case_sensitive_like = ON")
                .expect("pragma");
            let mut lite_errors = Vec::new();
            for st in &s.setup {
                if let Err(e) = lite.execute_batch(st) {
                    lite_errors.push(format!("{e} {st}"));
                }
            }
            if !errors.is_empty() || !lite_errors.is_empty() {
                differ.push(format!(
                    "setup of database {dbs}: platodb {errors:?}, SQLite {lite_errors:?}"
                ));
            }
            writeln!(
                pg_script,
                "DROP SCHEMA IF EXISTS v CASCADE;\nCREATE SCHEMA v;\nSET search_path = v;"
            )
            .unwrap();
            for st in &s.setup {
                writeln!(pg_script, "{st};").unwrap();
            }
            let mut stmts: Vec<(String, bool, String)> = s
                .tables
                .iter()
                .map(|(t, _)| {
                    (format!("SELECT * FROM {t}"), false, format!("table {t}"))
                })
                .collect();
            for _ in 0..50.min(n - done) {
                let q = g.query(&s);
                done += 1;
                for (sql, ordered) in statements(&q) {
                    stmts.push((sql, ordered, format!("query {done}")));
                }
            }
            for (sql, ordered, what) in stmts {
                let (a, types) = platodb(&db, &sql);
                let b = sqlite(&lite, &sql);
                compared += 1;
                if !same(&a, &b, ordered) {
                    differ.push(format!(
                        "SQLite, database {dbs}, {what}:\n  {sql}\n  platodb: {a:?}\n  SQLite:  {b:?}\n  setup: {}",
                        s.setup.join("; ")
                    ));
                }
                writeln!(pg_script, "\\echo #{}", cases.len()).unwrap();
                writeln!(pg_script, "{sql};").unwrap();
                cases.push(Case {
                    sql,
                    ordered,
                    types,
                    platodb: a,
                    what: format!("database {dbs}, {what}"),
                });
            }
        }
        let lite_differ = differ.len();
        println!(
            "{dbs} databases, {compared} statements compared: {} the same, {lite_differ} different",
            compared - lite_differ as u64
        );
        if let Some(conn) = pg {
            pg_compare(conn, &pg_script, &cases, &mut differ);
        }
        for d in &differ {
            println!("== {d}");
        }
        if !differ.is_empty() {
            std::process::exit(1);
        }
    }

    /// Runs the whole script through psql at once and reads its answers
    /// back by the `#N` lines between them; errors come with their line.
    fn pg_compare(
        conn: &str,
        script: &str,
        cases: &[Case],
        differ: &mut Vec<String>,
    ) {
        let dir =
            std::env::temp_dir().join(format!("versus-{}", std::process::id()));
        std::fs::create_dir_all(&dir).expect("temp dir");
        let file = dir.join("pg.sql");
        let script = format!("\\set VERBOSITY sqlstate\n{script}");
        std::fs::write(&file, &script).expect("write script");
        let out = std::process::Command::new("psql")
            .args([
                "-X",
                "-q",
                "-A",
                "-t",
                "-F",
                "|",
                "-P",
                "null=NULL",
                "-d",
                conn,
                "-f",
            ])
            .arg(&file)
            .output()
            .expect("psql");
        let version = std::process::Command::new("psql")
            .args(["-X", "-A", "-t", "-d", conn, "-c", "SHOW server_version"])
            .output()
            .map(|o| String::from_utf8_lossy(&o.stdout).trim().to_string())
            .unwrap_or_default();
        let stdout = String::from_utf8_lossy(&out.stdout);
        let stderr = String::from_utf8_lossy(&out.stderr);
        // Which case each line of the script belongs to.
        let mut case_of_line = BTreeMap::new();
        let mut current = None;
        for (i, l) in script.lines().enumerate() {
            if let Some(k) = l.strip_prefix("\\echo #") {
                current = k.parse::<usize>().ok();
            } else if l.starts_with("DROP SCHEMA") {
                current = None;
            }
            case_of_line.insert(i + 1, current);
        }
        let mut errors: BTreeMap<usize, String> = BTreeMap::new();
        let mut setup_errors = Vec::new();
        for l in stderr.lines() {
            // psql:FILE:LINE: ERROR:  22012
            let fields: Vec<&str> = l.split(':').collect();
            let msg = fields.last().unwrap_or(&"").trim().to_string();
            let line = fields.iter().find_map(|f| f.parse::<usize>().ok());
            if !l.contains("ERROR") {
                continue;
            }
            match line.and_then(|n| case_of_line.get(&n).copied().flatten()) {
                Some(k) => {
                    errors.insert(k, msg);
                }
                None => setup_errors.push(l.to_string()),
            }
        }
        let mut rows: BTreeMap<usize, Vec<String>> = BTreeMap::new();
        let mut current = None;
        for l in stdout.lines() {
            if let Some(k) = l.strip_prefix('#') {
                current = k.parse::<usize>().ok();
                if let Some(k) = current {
                    rows.insert(k, Vec::new());
                }
                continue;
            }
            if let Some(k) = current {
                rows.entry(k).or_default().push(l.to_string());
            }
        }
        let mut same_count = 0;
        let before = differ.len();
        for (k, c) in cases.iter().enumerate() {
            let b: Answer = match errors.get(&k) {
                Some(e) => Err(e.clone()),
                None => Ok(rows
                    .get(&k)
                    .map(|rs| {
                        rs.iter()
                            .map(|r| {
                                let f: Vec<String> = r
                                    .split('|')
                                    .enumerate()
                                    .map(|(i, x)| pg_norm(x, c.types.get(i)))
                                    .collect();
                                f.join("|")
                            })
                            .collect()
                    })
                    .unwrap_or_default()),
            };
            if same(&c.platodb, &b, c.ordered) {
                same_count += 1;
            } else {
                differ.push(format!(
                    "PostgreSQL, {}:\n  {}\n  platodb:    {:?}\n  PostgreSQL: {b:?}",
                    c.what, c.sql, c.platodb
                ));
            }
        }
        println!(
            "against PostgreSQL {version}: {} statements compared: {same_count} the same, {} different; setup errors: {}",
            cases.len(),
            differ.len() - before,
            setup_errors.len()
        );
        for e in setup_errors.iter().take(5) {
            println!("  {e}");
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

#[cfg(not(target_family = "wasm"))]
fn main() {
    run::main();
}

#[cfg(target_family = "wasm")]
fn main() {
    eprintln!("versus compares with SQLite through rusqlite: native only");
}
