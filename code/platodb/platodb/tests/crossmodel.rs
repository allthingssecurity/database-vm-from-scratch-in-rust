//! Chapter 18: a graph walk planned among the joins of a query gives the
//! rows of the plain joins it stands for, wherever the planner puts it;
//! several requests of several front ends linked into one program are
//! one transaction (all of their writes, or none); and a statement reads
//! one snapshot of every model while another connection commits.
use platodb::{Database, Fixed, Kv, Options, Source, Value};
use platodb_store::MemVfs;
use std::path::Path;

const HOST: Fixed = Fixed {
    now: 1_796_688_000_000_000,
    seed: 18,
    fuel: 1_000_000_000,
};

struct Rng(u64);

impl Rng {
    fn below(&mut self, n: u64) -> u64 {
        self.0 = self
            .0
            .wrapping_mul(6364136223846793005)
            .wrapping_add(1442695040888963407);
        (self.0 >> 33) % n
    }
}

fn open(vfs: &MemVfs) -> Database {
    Database::open_with(
        vfs,
        Path::new("x.db"),
        Options::default(),
        Box::new(HOST),
    )
    .unwrap()
}

fn exec(d: &Database, sql: &str) {
    let mut st = d
        .prepare(Source::sql(sql))
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    while st.step().unwrap_or_else(|e| panic!("{sql}: {e}")) {}
}

fn rows(d: &Database, sql: &str) -> Vec<String> {
    let mut st = d
        .prepare(Source::sql(sql))
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut out = Vec::new();
    while st.step().unwrap_or_else(|e| panic!("{sql}: {e}")) {
        out.push(format!("{:?}", st.row()));
    }
    out.sort();
    out
}

fn plan(d: &Database, sql: &str) -> String {
    rows(d, &format!("EXPLAIN QUERY PLAN {sql}")).join("\n")
}

const USERS: u64 = 80;

/// Users in three cities, a skewed follows graph, posts, profiles.
fn load(d: &Database, seed: u64, analyze: bool) {
    for s in [
        "CREATE TABLE users (id int PRIMARY KEY, name text, city text)",
        "CREATE TABLE follows (src int, dst int, PRIMARY KEY (src, dst))",
        "CREATE TABLE posts (id int PRIMARY KEY, author int, at int)",
        "CREATE INDEX posts_author ON posts (author)",
        "CREATE COLLECTION profiles",
    ] {
        exec(d, s);
    }
    let mut r = Rng(seed);
    for i in 0..USERS {
        let city = ["'p'", "'q'", "'r'"][r.below(3) as usize];
        exec(
            d,
            &format!("INSERT INTO users VALUES ({i}, 'u{i}', {city})"),
        );
        exec(
            d,
            &format!(
                "INSERT INTO profiles VALUES ({i}, '{{\"bio\": \"b{}\"}}')",
                r.below(5)
            ),
        );
    }
    let mut seen = std::collections::HashSet::new();
    while seen.len() < 320 {
        let src = if r.below(3) == 0 {
            r.below(5)
        } else {
            r.below(USERS)
        };
        let dst = r.below(USERS);
        if seen.insert((src, dst)) {
            exec(d, &format!("INSERT INTO follows VALUES ({src}, {dst})"));
        }
    }
    for p in 0..200 {
        exec(
            d,
            &format!(
                "INSERT INTO posts VALUES ({p}, {}, {})",
                r.below(USERS),
                r.below(10)
            ),
        );
    }
    exec(d, "CREATE GRAPH social EDGE follows FROM users TO users");
    if analyze {
        exec(d, "ANALYZE");
    }
}

/// Queries with a walk among other tables, and joins of `follows` in
/// place of the walk, whose rows together are its rows.
const CASES: &[(&str, &[&str])] = &[
    (
        // The signature query's shape: a seek drives the walk, the walk
        // drives seeks, an index search and a document.
        "SELECT u.id, JSON_VALUE(p.doc, '$.bio'), po.id FROM users me, \
         GRAPH_TABLE (social MATCH (a)->(f)->(x) COLUMNS (a.id AS me, \
         x.id AS who)) g, users u, posts po, profiles p WHERE me.id = 3 \
         AND g.me = me.id AND u.id = g.who AND u.city = me.city \
         AND po.author = u.id AND po.at >= 5 AND p.id = u.id",
        &[
            "SELECT u.id, JSON_VALUE(p.doc, '$.bio'), po.id FROM users me, \
         follows f1, follows f2, users u, posts po, profiles p \
         WHERE me.id = 3 AND f1.src = me.id AND f2.src = f1.dst \
         AND u.id = f2.dst AND u.city = me.city AND po.author = u.id \
         AND po.at >= 5 AND p.id = u.id",
        ],
    ),
    (
        // Driven at its far end: the walk runs backwards.
        "SELECT g.a, u.name FROM users u, GRAPH_TABLE (social MATCH \
         (a)->(b) COLUMNS (a.id AS a, b.id AS b)) g WHERE u.id = 4 \
         AND g.b = u.id",
        &[
            "SELECT f.src, u.name FROM users u, follows f WHERE u.id = 4 \
         AND f.dst = u.id",
        ],
    ),
    (
        // Nothing to drive it: the walk scans, the tables follow it.
        "SELECT g.a, g.b, u.city FROM GRAPH_TABLE (social MATCH (a)->(b) \
         COLUMNS (a.id AS a, b.id AS b)) g, users u WHERE u.id = g.b \
         AND u.city = 'q'",
        &["SELECT f.src, f.dst, u.city FROM follows f, users u \
         WHERE u.id = f.dst AND u.city = 'q'"],
    ),
    (
        // A quantified walk driven by a table.
        "SELECT me.name, g.b FROM users me, GRAPH_TABLE (social MATCH \
         (a)->{1,2}(b) COLUMNS (a.id AS a, b.id AS b)) g WHERE \
         me.city = 'r' AND me.id < 10 AND g.a = me.id",
        &[
            "SELECT me.name, f.dst FROM users me, follows f WHERE \
             me.city = 'r' AND me.id < 10 AND f.src = me.id",
            "SELECT me.name, f2.dst FROM users me, follows f1, follows f2 \
             WHERE me.city = 'r' AND me.id < 10 AND f1.src = me.id \
             AND f2.src = f1.dst",
        ],
    ),
    (
        // Grouped over a walk that a table drives.
        "SELECT me.name, count(*) FROM users me, GRAPH_TABLE (social MATCH \
         (a)->(b) COLUMNS (a.id AS a, b.id AS b)) g WHERE me.city = 'p' \
         AND g.a = me.id GROUP BY me.name",
        &["SELECT me.name, count(*) FROM users me, follows f WHERE \
           me.city = 'p' AND f.src = me.id GROUP BY me.name"],
    ),
];

#[test]
fn walks_among_joins_give_the_rows_of_their_joins() {
    let mut runs = 0;
    for seed in [18, 1818, 181818] {
        for analyze in [false, true] {
            let vfs = MemVfs::new();
            let d = open(&vfs);
            load(&d, seed, analyze);
            for (i, (walk, joins)) in CASES.iter().enumerate() {
                d.set_reference_intrinsics(false);
                let mut want = Vec::new();
                for j in *joins {
                    want.extend(rows(&d, j));
                }
                want.sort();
                assert!(!want.is_empty(), "seed {seed}: case {i}: no rows");
                for reference in [false, true] {
                    d.set_reference_intrinsics(reference);
                    let got = rows(&d, walk);
                    assert_eq!(
                        got,
                        want,
                        "seed {seed}, analyze {analyze}, reference \
                         {reference}: case {i}\n{}",
                        plan(&d, walk)
                    );
                    runs += 1;
                }
            }
        }
    }
    println!(
        "{} queries, 3 graphs, with and without ANALYZE, expand and its \
         reference program: {runs} runs, the rows of their joins",
        CASES.len()
    );
}

#[test]
fn a_driven_walk_seeks_its_start() {
    let vfs = MemVfs::new();
    let d = open(&vfs);
    load(&d, 18, true);
    let p = plan(&d, CASES[0].0);
    assert!(
        p.contains("graph social: seek users AS a by its key (a.id = me.id)"),
        "{p}"
    );
    let p = plan(&d, CASES[1].0);
    assert!(
        p.contains("seek users AS b by its key (b.id = u.id)"),
        "{p}"
    );
    assert!(p.contains("expand b <-[follows]- a"), "{p}");
}

/// The four-model sign-up of the chapter, as sources.
fn signup(id: i64, profile: i64) -> (Vec<Source>, Vec<Value>) {
    let parts = vec![
        Source::sql(&format!("INSERT INTO users VALUES ({id}, 'n{id}', 'p')")),
        Source::sql(&format!("INSERT INTO follows VALUES ({id}, 1)")),
        Source::sql(&format!(
            "INSERT INTO profiles VALUES ({profile}, '{{\"bio\": \"new\"}}')"
        )),
        Kv::put("sessions").into(),
        Kv::put("user_sessions").into(),
    ];
    let tok = Value::Text(format!("tok{id}"));
    let args = vec![
        tok.clone(),
        Value::Int(id),
        Value::Timestamp(1),
        Value::Int(id),
        tok,
    ];
    (parts, args)
}

fn counts(d: &Database) -> Vec<String> {
    let mut out = Vec::new();
    for q in [
        "SELECT count(*) FROM users",
        "SELECT count(*) FROM follows",
        "SELECT count(*) FROM profiles",
    ] {
        out.extend(rows(d, q));
    }
    for ks in ["sessions", "user_sessions"] {
        let s = d.exec(Kv::scan(ks), &[], |_| {}).unwrap();
        out.push(format!("{ks} {}", s.rows));
    }
    out
}

fn kv_spaces(d: &Database) {
    use platodb::Type::{Int, Text, Timestamp};
    d.create_keyspace("sessions", &[Text], &[Int, Timestamp])
        .unwrap();
    d.create_keyspace("user_sessions", &[Int, Text], &[])
        .unwrap();
}

#[test]
fn a_linked_transaction_writes_all_or_nothing() {
    let vfs = MemVfs::new();
    let d = open(&vfs);
    load(&d, 18, false);
    kv_spaces(&d);
    let before = counts(&d);
    // Commits: five requests, two front ends, one program.
    let (parts, args) = signup(500, 500);
    let mut st = d.prepare_transaction(parts).unwrap();
    assert_eq!(st.params(), 5);
    st.bind_all(&args).unwrap();
    while st.step().unwrap() {}
    // A user, an edge and its follows_dst entry, a profile, two keys.
    assert_eq!(st.stats().unwrap().changes, 6);
    st.finalize();
    let after = counts(&d);
    assert_ne!(before, after);
    // Fails at its third request (profile 500 exists): the user and the
    // edge it wrote are gone, the key-value puts never ran.
    let (parts, args) = signup(501, 500);
    let mut st = d.prepare_transaction(parts).unwrap();
    st.bind_all(&args).unwrap();
    let e = st.step().unwrap_err();
    assert!(e.to_string().contains("23505"), "{e}");
    st.finalize();
    assert_eq!(counts(&d), after);
    assert!(rows(&d, "SELECT * FROM users WHERE id = 501").is_empty());
    // Fails at its last request (a key-value put of the wrong type):
    // the three SQL writes before it go too.
    let (parts, mut args) = signup(502, 502);
    args[4] = Value::Int(7);
    let mut st = d.prepare_transaction(parts).unwrap();
    assert!(st.bind_all(&args).is_err() || st.step().is_err());
    st.finalize();
    assert_eq!(counts(&d), after);
    assert!(d.check_indexes().unwrap().iter().all(|l| l.1));
}

#[test]
fn what_cannot_be_linked() {
    let vfs = MemVfs::new();
    let d = open(&vfs);
    load(&d, 18, false);
    // DDL is a host operation, not a program.
    let e = d
        .prepare_transaction(vec![
            Source::sql("INSERT INTO users VALUES (900, 'x', 'p')"),
            Source::sql("CREATE TABLE t (id int PRIMARY KEY)"),
        ])
        .err()
        .unwrap();
    assert!(e.to_string().contains("0A000"), "{e}");
    // A program that commits on its own.
    let asm = ".program c\n        begin write\n        commit\n        \
               halt\n";
    let e = d
        .prepare_transaction(vec![Source::Asm(asm.into())])
        .err()
        .unwrap();
    assert!(e.to_string().contains("ends its own transaction"), "{e}");
    // Rows of two shapes.
    let e = d
        .prepare_transaction(vec![
            Source::sql("SELECT id FROM users WHERE id = 1"),
            Source::sql("SELECT name, city FROM users WHERE id = 1"),
        ])
        .err()
        .unwrap();
    assert!(e.to_string().contains("other columns"), "{e}");
    // Rows of one shape: both parts' rows, in order.
    let mut st = d
        .prepare_transaction(vec![
            Source::sql("SELECT name FROM users WHERE id = 1"),
            Source::sql("INSERT INTO users VALUES (901, 'y', 'q')"),
            Source::sql("SELECT name FROM users WHERE id = 901"),
        ])
        .unwrap();
    let mut got = Vec::new();
    while st.step().unwrap() {
        got.push(st.row()[0].to_string());
    }
    assert_eq!(got, ["'u1'", "'y'"]);
}

#[test]
fn a_paused_statement_reads_one_snapshot_of_every_model() {
    let dir = std::env::temp_dir()
        .join(format!("platodb-crossmodel-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let file = dir.join("s.db");
    let _ = std::fs::remove_file(&file);
    let _ = std::fs::remove_file(dir.join("s.db-wal"));
    let opened = || {
        Database::open_os(&file, Options::default(), Box::new(HOST)).unwrap()
    };
    let app = opened();
    load(&app, 18, true);
    kv_spaces(&app);
    let other = opened();
    let q = "SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') FROM users me, \
         GRAPH_TABLE (social MATCH (a)->(x) COLUMNS (a.id AS me, x.id AS \
         who)) g, users u, profiles p WHERE me.id = 0 AND g.me = me.id \
         AND u.id = g.who AND p.id = u.id";
    let before = rows(&app, q);
    assert!(before.len() >= 2, "{before:?}");
    let mut st = app.prepare(Source::sql(q)).unwrap();
    assert!(st.step().unwrap());
    let mut got = vec![format!("{:?}", st.row())];
    // In one transaction of another connection: a new user, whom user 0
    // follows, then every user renamed and every profile rewritten.
    let mut parts = vec![
        Source::sql("INSERT INTO users VALUES (700, 'n', 'p')"),
        Source::sql("INSERT INTO profiles VALUES (700, '{}')"),
        Source::sql("INSERT INTO follows VALUES (0, 700)"),
        Source::sql("UPDATE users SET name = 'renamed'"),
        Source::sql("UPDATE profiles SET doc = '{\"bio\": \"rewritten\"}'"),
    ];
    parts.push(Kv::put("sessions").into());
    let mut t = other.prepare_transaction(parts).unwrap();
    t.bind_all(&[
        Value::Text("t".into()),
        Value::Int(700),
        Value::Timestamp(1),
    ])
    .unwrap();
    while t.step().unwrap() {}
    t.finalize();
    while st.step().unwrap() {
        got.push(format!("{:?}", st.row()));
    }
    st.finalize();
    got.sort();
    assert_eq!(got, before);
    let after = rows(&app, q);
    assert_eq!(after.len(), before.len() + 1);
    assert!(
        after
            .iter()
            .all(|r| r.contains("renamed") && r.contains("rewritten")),
        "{after:?}"
    );
    drop(app);
    drop(other);
    let _ = std::fs::remove_dir_all(&dir);
}
