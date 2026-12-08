//! One snapshot against two round trips (chapter 18), on the file the
//! example `social` writes. Two connections to `social.db`, as two
//! processes would have: `app` reads, `other` writes.
//!
//! 1. `app` starts the signature query for user 4242, without its GROUP
//!    BY so that rows come out as the walk finds them, and takes one.
//! 2. `other` commits one linked transaction over four models: user
//!    23740 renames herself Sue (a row), rewrites her bio (a document),
//!    posts (a row and an index entry), follows 4242 (an edge) and ends
//!    her old session (two key-value entries).
//! 3. `app` takes the rest of its rows, read from the file after the
//!    commit: all as they were before it, the snapshot its first step
//!    took. A second run sees all of the commit.
//! 4. The same answer in two round trips, as an application without one
//!    statement would get it: names first, then bios. `other` changes
//!    them back in between, and the result pairs one state's name with
//!    the other state's bio: a row no transaction ever wrote.
//!
//! Native only: WASI has no file locks, so a WebAssembly build opens
//! one connection to a file (spec 12.5).
//!
//! cargo run --example snapshot [FILE]
use platodb::{Database, Fixed, Kv, Options, Result, Source, Value};
use platodb_store::OsVfs;
use std::path::Path;

/// The signature query: friends of friends of user 4242 who live in
/// 4242's city and posted this week, with their bio and latest post.
const SIGNATURE: &str = "SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') \
    AS bio, max(po.at) AS last_post \
    FROM users me, \
    GRAPH_TABLE (social MATCH (a)-[IS follows]->(f)-[IS follows]->(x) \
    COLUMNS (a.id AS me, x.id AS who)) g, users u, posts po, profiles p \
    WHERE me.id = 4242 AND g.me = me.id AND u.id = g.who \
    AND u.city = me.city AND u.id <> me.id \
    AND po.author = u.id AND po.at >= '2026-12-07 00:00:00' \
    AND p.id = u.id \
    GROUP BY u.id, u.name, JSON_VALUE(p.doc, '$.bio') \
    ORDER BY last_post DESC";

/// The rows the signature query groups: one for each path and post.
const STREAM: &str = "SELECT u.id, u.name, JSON_VALUE(p.doc, '$.bio') \
    AS bio, po.at FROM users me, \
    GRAPH_TABLE (social MATCH (a)-[IS follows]->(f)-[IS follows]->(x) \
    COLUMNS (a.id AS me, x.id AS who)) g, users u, posts po, profiles p \
    WHERE me.id = 4242 AND g.me = me.id AND u.id = g.who \
    AND u.city = me.city AND u.id <> me.id \
    AND po.author = u.id AND po.at >= '2026-12-07 00:00:00' \
    AND p.id = u.id";

/// Round trip one: the names.
const NAMES: &str = "SELECT u.id, u.name FROM users me, \
    GRAPH_TABLE (social MATCH (a)-[IS follows]->(f)-[IS follows]->(x) \
    COLUMNS (a.id AS me, x.id AS who)) g, users u, posts po \
    WHERE me.id = 4242 AND g.me = me.id AND u.id = g.who \
    AND u.city = me.city AND u.id <> me.id \
    AND po.author = u.id AND po.at >= '2026-12-07 00:00:00' \
    GROUP BY u.id, u.name ORDER BY u.id";

fn open(file: &str) -> Result<Database> {
    let host = Fixed {
        now: 1_797_206_400_000_000,
        seed: 18,
        fuel: 100_000_000,
    };
    Database::open_with(
        &OsVfs,
        Path::new(file),
        Options::default(),
        Box::new(host),
    )
}

fn show(row: &[Value]) -> String {
    let v: Vec<String> = row.iter().map(|v| v.to_string()).collect();
    format!("({})", v.join(", "))
}

/// Runs the requests as one transaction; prints what it changed.
fn commit(db: &Database, what: &str, parts: Vec<Source>, args: &[Value]) {
    let n = parts.len();
    let mut st = db.prepare_transaction(parts).expect("links");
    st.bind_all(args).expect("binds");
    while st.step().expect("commits") {}
    let s = st.stats().unwrap_or_default();
    println!(
        "other: {what}: {n} requests, one program of {} instructions, \
         {} changes, committed",
        st.program().code.len(),
        s.changes
    );
}

/// The rename and back: the same five requests with other values.
fn rename(name: &str, bio: &str, post: i64, at: &str) -> Vec<Source> {
    vec![
        Source::sql(&format!(
            "UPDATE users SET name = '{name}' WHERE id = 23740"
        )),
        Source::sql(&format!(
            "UPDATE profiles SET doc = '{{\"handle\": \"suis23740\", \
             \"bio\": \"{bio}\"}}' WHERE id = 23740"
        )),
        Source::sql(&format!(
            "INSERT INTO posts VALUES ({post}, 23740, '{at}', 'call me \
             {name}')"
        )),
        Kv::delete("sessions").into(),
        Kv::delete("user_sessions").into(),
    ]
}

fn main() -> Result<()> {
    let file = std::env::args().nth(1).unwrap_or("social.db".into());
    let app = open(&file)?;
    let other = open(&file)?;

    // Her session, to end it: user_sessions holds (user, token).
    let mut token = None;
    app.exec(
        Kv::scan("user_sessions").prefix(1),
        &[Value::Int(23740)],
        |r| {
            token = Some(r[1].clone());
        },
    )?;
    let token = token.expect("user 23740 has a session");

    println!("1. app: the signature query's rows, the first one");
    let mut st = app.prepare(Source::sql(STREAM))?;
    st.step()?;
    println!("app: {}", show(st.row()));

    println!("2. other: one transaction, four models");
    let mut parts = rename(
        "Sue",
        "Sue. Cyclist, hiking, sql",
        249841,
        "2026-12-13 21:00:00",
    );
    parts.insert(
        3,
        Source::sql(
            "INSERT INTO follows VALUES (23740, 4242, '2026-12-13 21:00:00')",
        ),
    );
    let args = [token.clone(), Value::Int(23740), token.clone()];
    commit(&other, "Suis becomes Sue", parts, &args);

    println!("3. app: the rest of the same run");
    let mut rows = 1;
    while st.step()? {
        println!("app: {}", show(st.row()));
        rows += 1;
    }
    println!("app: {rows} rows, every one from the snapshot of step 1");
    st.finalize();
    println!("app: the same rows, run again");
    let mut again = 0;
    app.exec(Source::sql(STREAM), &[], |r| {
        println!("app: {}", show(r));
        again += 1;
    })?;
    println!("app: {again} rows, the commit's among them");
    println!("app: the signature query");
    app.exec(Source::sql(SIGNATURE), &[], |r| {
        println!("app: {}", show(r))
    })?;

    println!("4. app: two round trips, names then bios");
    let mut names = Vec::new();
    app.exec(Source::sql(NAMES), &[], |r| names.push(r.to_vec()))?;
    // In between, she changes her mind: back to Suis, old bio.
    let back = rename(
        "Suis",
        "Cyclist who likes hiking and sql",
        249842,
        "2026-12-13 22:00:00",
    );
    // Her session ended in step 2; this time the deletes find nothing.
    commit(&other, "Sue becomes Suis again", back, &args);
    for n in &names {
        let mut bio = Value::Null;
        app.exec(
            Source::sql(&format!(
                "SELECT JSON_VALUE(doc, '$.bio') FROM profiles WHERE id = {}",
                n[0]
            )),
            &[],
            |r| bio = r[0].clone(),
        )?;
        println!("app: ({}, {}, {bio})", n[0], n[1]);
    }
    app.exec(Source::sql(SIGNATURE), &[], |r| {
        println!("app, one statement now: {}", show(r))
    })?;
    app.close()?;
    other.close()
}
