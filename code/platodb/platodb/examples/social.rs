//! The social app in one file (chapter 18): every model of the book's
//! running example in `social.db`, written through platodb's library.
//!
//! - `users (id, name, city, joined)` and `posts (id, author, at, text)`,
//!   tables, with the index `posts_author`;
//! - `follows (src, dst, since)`, a table made the edges of the property
//!   graph `social` (CREATE GRAPH adds the index `follows_dst`);
//! - `profiles`, a collection: one JSON document per user, with a bio
//!   (one in sixteen has none);
//! - `sessions (token) -> (user, expires)` and `user_sessions (user,
//!   token)`, key-value spaces written with the KV front end.
//!
//! N users (100,000 by default); follows as in chapter 17's example (up
//! to eleven each, a quarter of them to the hundred first users); zero
//! to five posts each, in the three weeks to Sunday 2026-12-13; a
//! session for one user in ten, expiring before 2027. Then ANALYZE, so the planner knows how
//! many edges a user has. Everything comes from SplitMix64 with seed 18,
//! so every run, native or WebAssembly, writes the same file and prints
//! the same lines. With OUTDIR it also writes the same data for SQLite
//! (`social-sqlite.sql`) and for PostgreSQL (`users.tsv`, `follows.tsv`,
//! `posts.tsv`, `profiles.tsv`, `sessions.tsv`, for COPY).
//!
//! cargo run --example social [FILE [N [OUTDIR]]]
use platodb::{Database, Fixed, Kv, Options, Result, Source, Type, Value};
use platodb_store::OsVfs;
use std::fmt::Write;
use std::path::Path;

/// 2026-01-01T00:00:00Z in microseconds, a day, an hour.
const JAN_01: i64 = 1_767_225_600_000_000;
const DAY: i64 = 86_400_000_000;
const HOUR: i64 = 3_600_000_000;
/// Posts fall in the 21 days from Monday 2026-11-23 to Sunday 12-13.
const NOV_23: i64 = JAN_01 + 326 * DAY;
const CITIES: [&str; 8] = [
    "Pune", "Lisbon", "Austin", "Nairobi", "Osaka", "Recife", "Tartu", "Cork",
];
const CELEBRITIES: u64 = 100;
const SYL: [&str; 16] = [
    "ka", "lo", "mi", "ra", "su", "te", "no", "va", "di", "pe", "zu", "an",
    "el", "or", "is", "ub",
];
const ROLES: [&str; 8] = [
    "Baker", "Coder", "Nurse", "Rower", "Teacher", "Painter", "Student",
    "Cyclist",
];
const TAGS: [&str; 8] = [
    "rust", "go", "sql", "chess", "jazz", "hiking", "ml", "bikes",
];
const WORDS: [&str; 8] = [
    "today", "new", "trip", "photo", "notes", "recipe", "match", "release",
];

fn splitmix(s: &mut u64) -> u64 {
    platodb_vm::host::splitmix64(s)
}

/// A two-syllable name, lower case.
fn syllables(r: &mut u64) -> String {
    let b = splitmix(r);
    (0..2)
        .map(|i| SYL[((b >> (4 * i)) & 15) as usize])
        .collect()
}

fn capital(s: &str) -> String {
    let mut c = s.chars();
    c.next().unwrap().to_uppercase().chain(c).collect()
}

/// A timestamp of 2026 as SQL text, for SQLite and PostgreSQL.
fn ts(t: i64) -> String {
    let days = (t - JAN_01) / DAY;
    let hour = (t - JAN_01) % DAY / HOUR;
    // 2026 is not a leap year.
    const MONTHS: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let (mut m, mut d) = (0, days);
    while d >= MONTHS[m] {
        d -= MONTHS[m];
        m += 1;
    }
    format!("2026-{:02}-{:02} {hour:02}:00:00", m + 1, d + 1)
}

/// A session token: 22 characters of base64url.
fn token(r: &mut u64) -> String {
    const B64: &[u8; 64] =
        b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let bits = [splitmix(r), splitmix(r), splitmix(r)];
    (0..22)
        .map(|i| B64[((bits[i / 10] >> (6 * (i % 10))) & 63) as usize] as char)
        .collect()
}

/// Runs one statement to its end; returns its instructions.
fn run(db: &Database, sql: &str) -> Result<u64> {
    let mut st = db.prepare(Source::sql(sql))?;
    while st.step()? {}
    let n = st.stats().map_or(0, |s| s.steps);
    if let Some(m) = st.message() {
        println!("{m}");
    }
    st.finalize();
    Ok(n)
}

/// Rows sent a thousand to an INSERT (posts, whose INSERT also writes
/// their index, 250: a program of a thousand would ask the verifier for
/// more work than its limit, spec 10.2).
struct Out {
    table: &'static str,
    size: usize,
    rows: Vec<String>,
    steps: u64,
    count: u64,
}

impl Out {
    fn new(table: &'static str) -> Out {
        Out {
            table,
            size: if table == "posts" { 250 } else { 1000 },
            rows: Vec::new(),
            steps: 0,
            count: 0,
        }
    }

    fn add(&mut self, db: &Database, row: String) -> Result<()> {
        self.rows.push(row);
        self.count += 1;
        if self.rows.len() == self.size {
            self.flush(db)?;
        }
        Ok(())
    }

    fn flush(&mut self, db: &Database) -> Result<()> {
        if !self.rows.is_empty() {
            let sql = format!(
                "INSERT INTO {} VALUES {}",
                self.table,
                self.rows.join(", ")
            );
            self.steps += run(db, &sql)?;
            self.rows.clear();
        }
        Ok(())
    }
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let file = args.next().unwrap_or("social.db".into());
    let n: u64 = match args.next() {
        Some(a) => a
            .parse()
            .map_err(|_| platodb::Error::Usage(format!("not a count: {a}")))?,
        None => 100_000,
    };
    let outdir = args.next();
    let host = Fixed {
        now: NOV_23 + 21 * DAY,
        seed: 18,
        fuel: 100_000_000,
    };
    let db = Database::open_with(
        &OsVfs,
        Path::new(&file),
        Options::default(),
        Box::new(host),
    )?;
    for ddl in [
        "CREATE TABLE users (id int PRIMARY KEY, name text, city text, \
         joined timestamp)",
        "CREATE TABLE posts (id int PRIMARY KEY, author int NOT NULL, \
         at timestamp, text text)",
        "CREATE INDEX posts_author ON posts (author)",
        "CREATE TABLE follows (src int, dst int, since timestamp, \
         PRIMARY KEY (src, dst))",
        "CREATE COLLECTION profiles",
    ] {
        run(&db, ddl)?;
    }
    use Type::{Int, Text, Timestamp};
    db.create_keyspace("sessions", &[Text], &[Int, Timestamp])?;
    db.create_keyspace("user_sessions", &[Int, Text], &[])?;
    let mut sqlite = String::from(
        "PRAGMA journal_mode = WAL;\n\
         CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, city TEXT, \
         joined TEXT);\n\
         CREATE TABLE posts (id INTEGER PRIMARY KEY, author INTEGER NOT \
         NULL, at TEXT, text TEXT);\n\
         CREATE TABLE follows (src INTEGER, dst INTEGER, since TEXT, \
         PRIMARY KEY (src, dst)) WITHOUT ROWID;\n\
         CREATE TABLE profiles (id INTEGER PRIMARY KEY, doc BLOB NOT NULL);\n\
         CREATE TABLE sessions (token TEXT PRIMARY KEY, user INTEGER, \
         expires TEXT) WITHOUT ROWID;\nBEGIN;\n",
    );
    let mut tsv: [(&str, String); 5] = [
        ("users", String::new()),
        ("follows", String::new()),
        ("posts", String::new()),
        ("profiles", String::new()),
        ("sessions", String::new()),
    ];
    let mut r = 18u64;

    // Users: a name, a city, a day of 2026 they joined.
    let users: Vec<(String, &str, i64)> = (0..n)
        .map(|_| {
            let name = capital(&syllables(&mut r));
            let city = CITIES[(splitmix(&mut r) % 8) as usize];
            let joined = JAN_01 + (splitmix(&mut r) % 300) as i64 * DAY;
            (name, city, joined)
        })
        .collect();
    let mut out = Out::new("users");
    for (i, (name, city, joined)) in users.iter().enumerate() {
        let id = i + 1;
        let j = ts(*joined);
        out.add(&db, format!("({id}, '{name}', '{city}', '{j}')"))?;
        let _ = writeln!(
            sqlite,
            "INSERT INTO users VALUES ({id}, '{name}', '{city}', '{j}');"
        );
        let _ = writeln!(tsv[0].1, "{id}\t{name}\t{city}\t{j}");
    }
    out.flush(&db)?;
    println!("{} users, {} instructions", out.count, out.steps);

    // Follows: as chapter 17's example makes them.
    let mut out = Out::new("follows");
    for src in 1..=n {
        let mut dsts: Vec<u64> = Vec::new();
        for _ in 0..splitmix(&mut r) % 12 {
            let dst = if splitmix(&mut r).is_multiple_of(4) {
                1 + splitmix(&mut r) % CELEBRITIES.min(n)
            } else {
                1 + splitmix(&mut r) % n
            };
            if dst != src && !dsts.contains(&dst) {
                dsts.push(dst);
            }
        }
        dsts.sort();
        for dst in dsts {
            let a = users[src as usize - 1].2;
            let b = users[dst as usize - 1].2;
            let since = ts(a.max(b));
            out.add(&db, format!("({src}, {dst}, '{since}')"))?;
            let _ = writeln!(
                sqlite,
                "INSERT INTO follows VALUES ({src}, {dst}, '{since}');"
            );
            let _ = writeln!(tsv[1].1, "{src}\t{dst}\t{since}");
        }
    }
    out.flush(&db)?;
    println!("{} follows, {} instructions", out.count, out.steps);

    // Posts: zero to five a user, at a whole hour of the three weeks.
    let mut out = Out::new("posts");
    let mut id = 0;
    for author in 1..=n {
        for _ in 0..splitmix(&mut r) % 6 {
            id += 1;
            let at = NOV_23
                + (splitmix(&mut r) % 21) as i64 * DAY
                + (splitmix(&mut r) % 24) as i64 * HOUR;
            let w = splitmix(&mut r);
            let text = format!(
                "{} {}",
                WORDS[(w & 7) as usize],
                WORDS[((w >> 3) & 7) as usize]
            );
            let at = ts(at);
            out.add(&db, format!("({id}, {author}, '{at}', '{text}')"))?;
            let _ = writeln!(
                sqlite,
                "INSERT INTO posts VALUES ({id}, {author}, '{at}', '{text}');"
            );
            let _ = writeln!(tsv[2].1, "{id}\t{author}\t{at}\t{text}");
        }
    }
    out.flush(&db)?;
    println!("{} posts, {} instructions", out.count, out.steps);

    // Profiles: a handle, usually a bio, some tags.
    let mut out = Out::new("profiles");
    for uid in 1..=n {
        let handle = format!("{}{uid}", syllables(&mut r));
        let t = splitmix(&mut r);
        let tags: Vec<&str> = (0..1 + t % 3)
            .map(|i| TAGS[((t >> (8 + 3 * i)) & 7) as usize])
            .collect();
        let mut doc = format!("{{\"handle\": \"{handle}\"");
        if !splitmix(&mut r).is_multiple_of(16) {
            let role = ROLES[(splitmix(&mut r) % 8) as usize];
            let likes = tags.join(" and ");
            let _ = write!(doc, ", \"bio\": \"{role} who likes {likes}\"");
        }
        let quoted: Vec<String> =
            tags.iter().map(|t| format!("\"{t}\"")).collect();
        let _ = write!(doc, ", \"tags\": [{}]}}", quoted.join(", "));
        out.add(&db, format!("({uid}, '{doc}')"))?;
        let _ = writeln!(
            sqlite,
            "INSERT INTO profiles VALUES ({uid}, jsonb('{doc}'));"
        );
        let _ = writeln!(tsv[3].1, "{uid}\t{doc}");
    }
    out.flush(&db)?;
    println!("{} profiles, {} instructions", out.count, out.steps);

    // Sessions, through the key-value front end: a batch of 100 puts in
    // each keyspace per run.
    let mut batch = Kv::batch();
    for _ in 0..100 {
        batch = batch.put("sessions").put("user_sessions");
    }
    let mut st = db.prepare(batch)?;
    let (mut sessions, mut steps) = (0u64, 0u64);
    let mut args = Vec::new();
    for uid in (10..=n).step_by(10) {
        let tok = token(&mut r);
        let expires = NOV_23 + 21 * DAY + (splitmix(&mut r) % 18) as i64 * DAY;
        args.extend([Value::Text(tok.clone()), Value::Int(uid as i64)]);
        args.extend([Value::Timestamp(expires), Value::Int(uid as i64)]);
        args.push(Value::Text(tok.clone()));
        let e = ts(expires);
        let _ = writeln!(
            sqlite,
            "INSERT INTO sessions VALUES ('{tok}', {uid}, '{e}');"
        );
        let _ = writeln!(tsv[4].1, "{tok}\t{uid}\t{e}");
        sessions += 1;
        if args.len() == 500 {
            st.bind_all(&args)?;
            while st.step()? {}
            steps += st.stats().map_or(0, |s| s.steps);
            args.clear();
        }
    }
    st.finalize();
    // The last few, one put each way at a time.
    for c in args.chunks(5) {
        db.exec(Kv::put("sessions"), &c[..3], |_| {})?;
        db.exec(
            Kv::put("user_sessions"),
            &[c[3].clone(), c[4].clone()],
            |_| {},
        )?;
    }
    println!("{sessions} sessions, {steps} instructions in batches");

    run(&db, "CREATE GRAPH social EDGE follows FROM users TO users")?;
    run(&db, "ANALYZE")?;
    sqlite.push_str(
        "CREATE INDEX posts_author ON posts (author);\n\
         CREATE INDEX follows_dst ON follows (dst);\nCOMMIT;\nANALYZE;\n",
    );
    if let Some(dir) = outdir {
        let dir = Path::new(&dir);
        let write = |name: &str, body: &str| {
            std::fs::write(dir.join(name), body).map_err(|e| {
                platodb::Error::Usage(format!(
                    "{}: {e}",
                    dir.join(name).display()
                ))
            })
        };
        write("social-sqlite.sql", &sqlite)?;
        for (name, body) in &tsv {
            write(&format!("{name}.tsv"), body)?;
        }
    }
    db.close()
}
