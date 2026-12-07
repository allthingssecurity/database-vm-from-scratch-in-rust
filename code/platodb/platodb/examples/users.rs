//! The social app's users through SQL (chapter 13): a table made with
//! CREATE TABLE, a thousand users written by one prepared INSERT with
//! parameters, a lookup by primary key, a scan with a WHERE clause, and
//! a step that stops at each row. The host is fixed and the data comes
//! from SplitMix64 with seed 13, so every run, native or WebAssembly,
//! prints the same lines. With a second argument, it also writes the
//! same table as SQL text for SQLite (code/ch13-sql/README.md).
//!
//! cargo run --example users [FILE [SQLITE_SQL]]
use platodb::{Database, Fixed, Options, Result, Source, Statement, Value};
use platodb_store::OsVfs;
use std::fmt::Write;
use std::path::Path;

/// 2026-01-01T00:00:00Z in microseconds, and a day.
const JAN_01: i64 = 1_767_225_600_000_000;
const DAY: i64 = 86_400_000_000;
const CITIES: [&str; 8] = [
    "Pune", "Lisbon", "Austin", "Nairobi", "Osaka", "Recife", "Tartu", "Cork",
];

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
    let mut name = String::new();
    for i in 0..2 {
        name.push_str(SYL[((b >> (4 * i)) & 15) as usize]);
    }
    let mut c = name.chars();
    let name: String = c.next().unwrap().to_uppercase().chain(c).collect();
    let city = CITIES[(splitmix(r) % 8) as usize];
    let joined = JAN_01 + (splitmix(r) % 365) as i64 * DAY;
    (name, city, joined)
}

/// Runs a statement to its end; prints its first rows and its counts.
fn show(st: &mut Statement<'_>, first: usize) -> Result<()> {
    let names: Vec<String> = st
        .columns()
        .iter()
        .map(|c| format!("{} {}", c.name, c.ty.name()))
        .collect();
    println!("columns: {}", names.join(", "));
    let mut n = 0;
    while st.step()? {
        if n < first {
            let row: Vec<String> =
                st.row().iter().map(|v| v.to_string()).collect();
            println!("({})", row.join(", "));
        }
        n += 1;
    }
    let s = st.stats().expect("the run has ended");
    let rows = if s.rows == 1 { "row" } else { "rows" };
    println!("{} {rows}, {} instructions", s.rows, s.steps);
    Ok(())
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let file = args.next().unwrap_or("users.db".into());
    let host = Fixed {
        now: JAN_01 + 365 * DAY,
        seed: 13,
        fuel: 100_000_000,
    };
    let db = Database::open_with(
        &OsVfs,
        Path::new(&file),
        Options::default(),
        Box::new(host),
    )?;
    let create = "CREATE TABLE users (id int PRIMARY KEY, name text, \
                  city text, joined timestamp)";
    db.prepare(Source::sql(create))?.step()?;
    println!("-- 1000 users, one prepared INSERT");
    let mut insert =
        db.prepare(Source::sql("INSERT INTO users VALUES ($1, $2, $3, $4)"))?;
    let mut sqlite = String::from(
        "CREATE TABLE users (id INTEGER PRIMARY KEY, name TEXT, \
         city TEXT, joined INTEGER);\nBEGIN;\n",
    );
    let mut r = 13u64;
    for id in 1..=1000 {
        let (name, city, joined) = user(&mut r);
        insert.bind_all(&[
            Value::Int(id),
            Value::Text(name.clone()),
            Value::Text(city.into()),
            Value::Timestamp(joined),
        ])?;
        insert.step()?;
        insert.reset();
        let _ = writeln!(
            sqlite,
            "INSERT INTO users VALUES ({id}, '{name}', '{city}', {joined});"
        );
    }
    sqlite.push_str("COMMIT;\n");
    let p = insert.program();
    println!(
        "{} parameters, {} instructions in the program",
        p.regs.iter().filter(|r| r.param).count(),
        p.code.len()
    );
    insert.finalize();

    println!("-- a lookup by primary key");
    let mut get =
        db.prepare(Source::sql("SELECT name, city FROM users WHERE id = $1"))?;
    for id in [42, 1001] {
        get.bind(0, Value::Int(id))?;
        show(&mut get, 1)?;
        get.reset();
    }
    get.finalize();

    println!("-- a scan with a WHERE clause");
    let mut scan = db.prepare(Source::sql(
        "SELECT id, name FROM users WHERE city = 'Pune' \
         AND joined >= '2026-07-01'",
    ))?;
    show(&mut scan, 3)?;
    scan.finalize();

    println!("-- step stops at each row");
    let mut all = db.prepare(Source::sql("SELECT name FROM users"))?;
    for _ in 0..3 {
        all.step()?;
        let s = all.stats().expect("the run is in the middle");
        println!(
            "row {}: {} after {} instructions",
            s.rows,
            all.row()[0],
            s.steps
        );
    }
    // Stopping here costs nothing more: reset ends the run.
    all.reset();
    show(&mut all, 0)?;
    all.finalize();

    if let Some(out) = args.next() {
        std::fs::write(&out, sqlite)
            .map_err(|e| platodb::Error::Usage(format!("{out}: {e}")))?;
    }
    db.close()
}
