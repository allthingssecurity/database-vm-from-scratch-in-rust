//! The SQL front end through the library (chapter 13): prepared
//! statements with parameters, result columns, a step that stops at each
//! row, and the one-run-at-a-time rule.
use platodb::{Database, Error, Fixed, Options, Source, Type, Value};
use platodb_store::MemVfs;
use std::path::Path;

const HOST: Fixed = Fixed {
    now: 1_796_169_600_000_000,
    seed: 13,
    fuel: 1_000_000,
};

fn db(vfs: &MemVfs) -> Database {
    let p = Path::new("t.db");
    Database::open_with(vfs, p, Options::default(), Box::new(HOST)).unwrap()
}

fn exec(d: &Database, sql: &str) {
    let mut st = d.prepare(Source::sql(sql)).unwrap();
    while st.step().unwrap() {}
}

fn users(d: &Database, n: i64) {
    exec(
        d,
        "CREATE TABLE users (id int PRIMARY KEY, name text, city text)",
    );
    let mut put = d
        .prepare(Source::sql("INSERT INTO users VALUES ($1, $2, $3)"))
        .unwrap();
    for i in 1..=n {
        let city = if i % 3 == 0 { "Pune" } else { "Lisbon" };
        put.bind_all(&[
            Value::Int(i),
            Value::Text(format!("user{i}")),
            Value::Text(city.into()),
        ])
        .unwrap();
        assert!(!put.step().unwrap());
        put.reset();
    }
}

#[test]
fn parameters_take_their_types_from_where_they_stand() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    users(&d, 10);
    let mut st = d
        .prepare(Source::sql("SELECT name FROM users WHERE id = $1"))
        .unwrap();
    let p = st.program();
    let params: Vec<Type> =
        p.regs.iter().filter(|r| r.param).map(|r| r.ty).collect();
    assert_eq!(params, [Type::Int]);
    assert_eq!(st.columns()[0].name, "name");
    st.bind(0, Value::Int(9)).unwrap();
    assert!(st.step().unwrap());
    assert_eq!(st.row(), [Value::Text("user9".into())]);
    assert!(!st.step().unwrap());
}

#[test]
fn step_stops_at_each_row() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    users(&d, 1000);
    let mut st = d.prepare(Source::sql("SELECT id FROM users")).unwrap();
    assert!(st.step().unwrap());
    // The first row after a handful of instructions, not after the scan
    // of 1,000 rows (chapter 12's step ran them all first).
    let first = st.stats().unwrap();
    assert_eq!((first.rows, first.steps), (1, 6));
    let mut n = 1;
    while st.step().unwrap() {
        n += 1;
    }
    assert_eq!(n, 1000);
    assert_eq!(st.stats().unwrap().rows, 1000);
}

#[test]
fn a_statement_in_its_run_holds_the_database() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    users(&d, 5);
    let mut scan = d.prepare(Source::sql("SELECT id FROM users")).unwrap();
    assert!(scan.step().unwrap());
    let other = d.prepare(Source::sql("SELECT 1"));
    let code = other.err().and_then(|e| e.code());
    assert_eq!(code, Some("25001"));
    assert!(matches!(
        d.get("users", &[Value::Int(1)]),
        Err(Error::Store(_))
    ));
    // reset abandons the run and rolls its transaction back.
    scan.reset();
    exec(&d, "INSERT INTO users VALUES (6, 'six', 'Pune')");
    // A statement dropped in the middle: the next call rolls it back.
    let mut again = d.prepare(Source::sql("SELECT id FROM users")).unwrap();
    assert!(again.step().unwrap());
    drop(again);
    exec(&d, "INSERT INTO users VALUES (7, 'seven', 'Pune')");
    let mut all = d.prepare(Source::sql("SELECT id FROM users")).unwrap();
    let mut n = 0;
    while all.step().unwrap() {
        n += 1;
    }
    assert_eq!(n, 7);
}

#[test]
fn a_failed_insert_changes_nothing() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    users(&d, 3);
    let mut st = d
        .prepare(Source::sql(
            "INSERT INTO users VALUES (4, 'a', 'b'), (2, 'dup', 'c')",
        ))
        .unwrap();
    let e = st.step().unwrap_err();
    assert_eq!(e.code(), Some("23505"));
    drop(st);
    let mut st = d
        .prepare(Source::sql("SELECT name FROM users WHERE id = 4"))
        .unwrap();
    assert!(!st.step().unwrap());
}

#[test]
fn errors_point_into_the_text() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    users(&d, 1);
    let sql = "SELECT nmae FROM users";
    let e = d.prepare(Source::sql(sql)).err().unwrap();
    assert_eq!(e.code(), Some("42703"));
    assert_eq!(
        e.caret(sql).unwrap(),
        "LINE 1: SELECT nmae FROM users\n               ^"
    );
}

fn rows(d: &Database, sql: &str) -> Vec<Vec<Value>> {
    let mut st = d.prepare(Source::sql(sql)).unwrap();
    let mut out = Vec::new();
    while st.step().unwrap() {
        out.push(st.row().to_vec());
    }
    out
}

/// Chapter 14: a statement prepared before CREATE INDEX compiles again
/// when it next runs, and then reads through the index; the index stays
/// in step with its table through updates and deletes.
#[test]
fn prepared_statements_see_a_new_index_and_indexes_stay_in_step() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    users(&d, 300);
    let q = "SELECT id FROM users WHERE city = 'Pune'";
    let mut st = d.prepare(Source::sql(q)).unwrap();
    assert_eq!(st.program().cursors.len(), 1);
    exec(&d, "CREATE INDEX users_city ON users (city)");
    let mut n = 0;
    while st.step().unwrap() {
        n += 1;
    }
    assert_eq!(n, 100);
    assert_eq!(st.program().cursors.len(), 2);
    st.finalize();
    exec(&d, "UPDATE users SET city = 'Pune' WHERE id % 10 = 1");
    exec(&d, "DELETE FROM users WHERE city = 'Lisbon' AND id > 200");
    exec(&d, "UPDATE users SET id = id + 1000 WHERE city = 'Pune'");
    let lines = d.check_indexes().unwrap();
    assert!(lines.iter().all(|l| l.1), "{lines:?}");
    let all = rows(&d, "SELECT id FROM users WHERE city = 'Pune'");
    let scan = rows(&d, "SELECT id FROM users WHERE city || '' = 'Pune'");
    assert_eq!(all, scan);
}

/// Chapter 14: a sort that spills to many runs gives the rows a sort in
/// memory gives, in the same order, ties in the order of the scan.
#[test]
fn a_spilled_sort_gives_the_same_rows() {
    let vfs = MemVfs::new();
    let d = db(&vfs);
    users(&d, 2000);
    let q = "SELECT city, name FROM users ORDER BY city DESC, length(name)";
    let mut st = d.prepare(Source::sql(q)).unwrap();
    let mut memory = Vec::new();
    while st.step().unwrap() {
        memory.push(st.row().to_vec());
    }
    assert_eq!(st.stats().unwrap().sort_runs, 0);
    st.finalize();
    d.set_sort_memory(Some(4096));
    let mut st = d.prepare(Source::sql(q)).unwrap();
    let mut spilled = Vec::new();
    while st.step().unwrap() {
        spilled.push(st.row().to_vec());
    }
    let s = st.stats().unwrap();
    assert!(s.sort_runs > 10, "{} runs", s.sort_runs);
    assert_eq!(s.sort_pages_written, s.sort_pages_read);
    assert_eq!(memory, spilled);
    assert_eq!(memory.len(), 2000);
    assert_eq!(memory[0][1], Value::Text("user3".into()));
}
