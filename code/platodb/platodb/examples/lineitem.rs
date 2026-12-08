//! A table shaped like TPC-H's `lineitem` (chapter 19), for two
//! questions derived from TPC-H's Q1 and Q6: sixteen columns, of which
//! each question reads four to seven.
//!
//! The rows follow the TPC-H specification's rules for this table in
//! spirit, not its generator: N orders (150,000 by default), each with
//! one to seven lines; an order date between 1992-01-01 and 1998-08-02;
//! ship, commit and receipt dates after it; quantity 1 to 50, discount
//! 0.00 to 0.10, tax 0.00 to 0.08; the return flag and line status
//! from the dates. Prices are floats (platodb has no decimal type), each
//! a whole number of cents. Everything comes from SplitMix64 with seed
//! 19, so every run, native or WebAssembly, writes the same file and
//! prints the same lines. Not TPC-H: no dbgen, no other table, no
//! timing rules; the numbers it gives are not TPC-H results.
//!
//! With OUTDIR it also writes `lineitem.tsv`, the same rows for SQLite,
//! DuckDB and PostgreSQL.
//!
//! cargo run --example lineitem [FILE [ORDERS [OUTDIR]]]
use platodb::{Database, Fixed, Options, Result, Source};
use platodb_store::OsVfs;
use std::fmt::Write;
use std::path::Path;

/// Days from 1970-01-01 to 1992-01-01, and the order dates' span.
const START: i64 = 8035;
const ORDER_DAYS: u64 = 2406;
/// 1995-06-17: lines received by then are returned (R) or accepted
/// (A), later ones not yet (N); shipped after it, open (O), else F.
const CURRENT: i64 = 9298;
const INSTRUCT: [&str; 4] = [
    "DELIVER IN PERSON",
    "COLLECT COD",
    "NONE",
    "TAKE BACK RETURN",
];
const MODE: [&str; 7] =
    ["REG AIR", "AIR", "RAIL", "SHIP", "TRUCK", "MAIL", "FOB"];
const WORDS: [&str; 12] = [
    "furiously",
    "quickly",
    "final",
    "pending",
    "ironic",
    "regular",
    "deposits",
    "requests",
    "accounts",
    "packages",
    "sleep",
    "haggle",
];

fn splitmix(s: &mut u64) -> u64 {
    platodb_vm::host::splitmix64(s)
}

fn below(r: &mut u64, n: u64) -> u64 {
    splitmix(r) % n
}

/// Days since 1970-01-01 as YYYY-MM-DD (Howard Hinnant's
/// civil_from_days).
fn date(days: i64) -> String {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}-{m:02}-{d:02} 00:00:00")
}

fn run(db: &Database, sql: &str) -> Result<u64> {
    let mut st = db.prepare(Source::sql(sql))?;
    while st.step()? {}
    if let Some(m) = st.message() {
        println!("{m}");
    }
    Ok(st.stats().map_or(0, |s| s.steps))
}

fn main() -> Result<()> {
    let mut args = std::env::args().skip(1);
    let file = args.next().unwrap_or("lineitem.db".into());
    let orders: u64 = match args.next() {
        Some(a) => a
            .parse()
            .map_err(|_| platodb::Error::Usage(format!("not a count: {a}")))?,
        None => 150_000,
    };
    let outdir = args.next();
    let host = Fixed {
        now: 1_796_601_600_000_000,
        seed: 19,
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
        "CREATE TABLE lineitem (l_orderkey int, l_partkey int, l_suppkey \
         int, l_linenumber int, l_quantity float, l_extendedprice float, \
         l_discount float, l_tax float, l_returnflag text, l_linestatus \
         text, l_shipdate timestamp, l_commitdate timestamp, l_receiptdate \
         timestamp, l_shipinstruct text, l_shipmode text, l_comment text, \
         PRIMARY KEY (l_orderkey, l_linenumber))",
    )?;
    let mut r = 19u64;
    let (mut rows, mut batch, mut steps, mut tsv) =
        (0u64, Vec::new(), 0u64, String::new());
    for o in 1..=orders {
        // TPC-H leaves gaps in order keys: 8 used of every 32.
        let orderkey = (o - 1) / 8 * 32 + (o - 1) % 8 + 1;
        let orderdate = START + below(&mut r, ORDER_DAYS) as i64;
        for line in 1..=1 + below(&mut r, 7) {
            let partkey = 1 + below(&mut r, 20_000);
            let suppkey = 1 + (partkey + below(&mut r, 4) * 251) % 1000;
            let qty = 1 + below(&mut r, 50);
            // TPC-H's retail price of a part, in cents.
            let retail =
                90_000 + (partkey / 10) % 20_001 + 100 * (partkey % 1000);
            let price = (qty * retail) as f64 / 100.0;
            let discount = below(&mut r, 11) as f64 / 100.0;
            let tax = below(&mut r, 9) as f64 / 100.0;
            let ship = orderdate + 1 + below(&mut r, 121) as i64;
            let commit = orderdate + 30 + below(&mut r, 61) as i64;
            let receipt = ship + 1 + below(&mut r, 30) as i64;
            let flag = if receipt <= CURRENT {
                ["R", "A"][below(&mut r, 2) as usize]
            } else {
                "N"
            };
            let status = if ship > CURRENT { "O" } else { "F" };
            let instruct = INSTRUCT[below(&mut r, 4) as usize];
            let mode = MODE[below(&mut r, 7) as usize];
            let mut comment = String::new();
            let len = 10 + below(&mut r, 34) as usize;
            while comment.len() < len {
                if !comment.is_empty() {
                    comment.push(' ');
                }
                comment.push_str(WORDS[below(&mut r, 12) as usize]);
            }
            comment.truncate(len);
            let comment = comment.trim_end().to_string();
            let (s, c, rc) = (date(ship), date(commit), date(receipt));
            batch.push(format!(
                "({orderkey}, {partkey}, {suppkey}, {line}, {qty}.0, \
                 {price:?}, {discount:?}, {tax:?}, '{flag}', '{status}', \
                 '{s}', '{c}', '{rc}', '{instruct}', '{mode}', '{comment}')"
            ));
            let _ = writeln!(
                tsv,
                "{orderkey}\t{partkey}\t{suppkey}\t{line}\t{qty}\t{price:?}\t\
                 {discount:?}\t{tax:?}\t{flag}\t{status}\t{s}\t{c}\t{rc}\t\
                 {instruct}\t{mode}\t{comment}"
            );
            rows += 1;
            if batch.len() == 500 {
                let sql =
                    format!("INSERT INTO lineitem VALUES {}", batch.join(", "));
                steps += run(&db, &sql)?;
                batch.clear();
            }
        }
    }
    if !batch.is_empty() {
        let sql = format!("INSERT INTO lineitem VALUES {}", batch.join(", "));
        steps += run(&db, &sql)?;
    }
    println!("{orders} orders, {rows} lines, {steps} instructions");
    run(&db, "ANALYZE lineitem")?;
    if let Some(dir) = outdir {
        let p = Path::new(&dir).join("lineitem.tsv");
        std::fs::write(&p, tsv).map_err(|e| {
            platodb::Error::Usage(format!("{}: {e}", p.display()))
        })?;
    }
    db.close()
}
