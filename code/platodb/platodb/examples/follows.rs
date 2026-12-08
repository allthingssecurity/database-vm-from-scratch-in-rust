//! The social app's follows graph (chapter 17): N users (100,000 by
//! default) and who follows whom, as two ordinary tables, `users` and
//! `follows`, written a thousand rows to an INSERT statement. Each user
//! follows up to eleven others; a quarter of those follows go to the
//! hundred first users, the app's celebrities, so a few vertices have
//! tens of thousands of followers and most have a handful: the skew real
//! social graphs have. Nobody follows themselves, and a follow is stored
//! once. The data comes from SplitMix64 with seed 17, so every run,
//! native or WebAssembly, writes the same rows and prints the same
//! lines. With more arguments it also writes the same rows for SQLite
//! (SQL text) and for PostgreSQL (two TSV files, for COPY)
//! (code/ch17-graph/README.md).
//!
//! cargo run --example follows [FILE [N [SQLITE_SQL [PG_USERS [PG_FOLLOWS]]]]]
use platodb::{Database, Fixed, Options, Result, Source};
use platodb_store::OsVfs;
use std::fmt::Write;
use std::path::Path;

/// 2026-01-01T00:00:00Z in microseconds, and a day.
const JAN_01: i64 = 1_767_225_600_000_000;
const DAY: i64 = 86_400_000_000;
const CITIES: [&str; 8] = [
    "Pune", "Lisbon", "Austin", "Nairobi", "Osaka", "Recife", "Tartu", "Cork",
];
const CELEBRITIES: u64 = 100;

fn splitmix(s: &mut u64) -> u64 {
    platodb_vm::host::splitmix64(s)
}

/// A user: a two-syllable name, a city, and a day of 2026 they joined.
fn user(r: &mut u64) -> (String, &'static str, i64) {
    const SYL: [&str; 16] = [
        "ka", "lo", "mi", "ra", "su", "te", "no", "va", "di", "pe", "zu", "an",
        "el", "or", "is", "ub",
    ];
    let b = splitmix(r);
    let lower: String = (0..2)
        .map(|i| SYL[((b >> (4 * i)) & 15) as usize])
        .collect();
    let mut c = lower.chars();
    let name: String = c.next().unwrap().to_uppercase().chain(c).collect();
    let city = CITIES[(splitmix(r) % 8) as usize];
    let joined = JAN_01 + (splitmix(r) % 365) as i64 * DAY;
    (name, city, joined)
}

/// A timestamp as SQL text, for SQLite and PostgreSQL.
fn ts(t: i64) -> String {
    let days = (t - JAN_01) / DAY;
    // 2026 is not a leap year.
    const MONTHS: [i64; 12] = [31, 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31];
    let (mut m, mut d) = (0, days);
    while d >= MONTHS[m] {
        d -= MONTHS[m];
        m += 1;
    }
    format!("2026-{:02}-{:02} 00:00:00", m + 1, d + 1)
}

/// Runs one statement to its end; returns its instructions.
fn run(db: &Database, sql: &str) -> Result<u64> {
    let mut st = db.prepare(Source::sql(sql))?;
    while st.step()? {}
    let n = st.stats().map_or(0, |s| s.steps);
    st.finalize();
    Ok(n)
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let file = args.next().unwrap_or("follows.db".into());
    let n: u64 = match args.next() {
        Some(a) => a
            .parse()
            .map_err(|_| platodb::Error::Usage(format!("not a count: {a}")))?,
        None => 100_000,
    };
    let host = Fixed {
        now: JAN_01 + 365 * DAY,
        seed: 17,
        fuel: 100_000_000,
    };
    let db = Database::open_with(
        &OsVfs,
        Path::new(&file),
        Options::default(),
        Box::new(host),
    )?;
    run(
        &db,
        "CREATE TABLE users (id int PRIMARY KEY, name text, city text, \
         joined timestamp)",
    )?;
    run(
        &db,
        "CREATE TABLE follows (src int, dst int, since timestamp, \
         PRIMARY KEY (src, dst))",
    )?;
    let mut sqlite = String::from(
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, city TEXT, \
         joined TEXT);\n\
         CREATE TABLE follows (src INTEGER, dst INTEGER, since TEXT, \
         PRIMARY KEY (src, dst)) WITHOUT ROWID;\nBEGIN;\n",
    );
    let (mut pg_users, mut pg_follows) = (String::new(), String::new());
    let mut r = 17u64;
    // The users first: every follow needs both its users' join days.
    let users: Vec<(String, &str, i64)> =
        (0..n).map(|_| user(&mut r)).collect();
    let mut steps = 0;
    for chunk in (1..=n).collect::<Vec<_>>().chunks(1000) {
        let mut insert = String::from("INSERT INTO users VALUES ");
        for (k, &id) in chunk.iter().enumerate() {
            let (name, city, joined) = &users[id as usize - 1];
            if k > 0 {
                insert.push_str(", ");
            }
            let _ =
                write!(insert, "({id}, '{name}', '{city}', '{}')", ts(*joined));
            let _ = writeln!(
                sqlite,
                "INSERT INTO users VALUES ({id}, '{name}', '{city}', '{}');",
                ts(*joined)
            );
            let _ = writeln!(pg_users, "{id}\t{name}\t{city}\t{}", ts(*joined));
        }
        steps += run(&db, &insert)?;
    }
    println!("{n} users, {steps} instructions");
    // Then the follows, a user's in order of whom they follow.
    let (mut edges, mut steps) = (0u64, 0);
    let mut rows: Vec<String> = Vec::new();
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
            // A follow starts after both users joined.
            let a = users[src as usize - 1].2;
            let b = users[dst as usize - 1].2;
            let since = ts(a.max(b));
            rows.push(format!("({src}, {dst}, '{since}')"));
            let _ = writeln!(
                sqlite,
                "INSERT INTO follows VALUES ({src}, {dst}, '{since}');"
            );
            let _ = writeln!(pg_follows, "{src}\t{dst}\t{since}");
            edges += 1;
            if rows.len() == 1000 {
                steps += run(
                    &db,
                    &format!("INSERT INTO follows VALUES {}", rows.join(", ")),
                )?;
                rows.clear();
            }
        }
    }
    if !rows.is_empty() {
        steps += run(
            &db,
            &format!("INSERT INTO follows VALUES {}", rows.join(", ")),
        )?;
    }
    sqlite.push_str("COMMIT;\n");
    println!("{edges} follows, {steps} instructions");
    for (out, body) in [
        (args.next(), sqlite),
        (args.next(), pg_users),
        (args.next(), pg_follows),
    ] {
        if let Some(out) = out {
            std::fs::write(&out, body)
                .map_err(|e| platodb::Error::Usage(format!("{out}: {e}")))?;
        }
    }
    db.close()
}
