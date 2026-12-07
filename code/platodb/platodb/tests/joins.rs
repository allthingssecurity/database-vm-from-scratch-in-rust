//! Chapter 15: every join method gives the same rows. Three tables of
//! random rows (with NULLs and repeated values), a list of joins, and
//! each join run under every mix of the planner's methods, with plenty
//! of query memory and with so little that every hash table spills; the
//! rows, sorted, must be those of plain nested loops. Then ANALYZE, and
//! the same again: statistics change plans, never answers.
use platodb::{Database, Fixed, Options, Source};
use platodb_store::MemVfs;
use std::path::Path;

const HOST: Fixed = Fixed {
    now: 1_796_169_600_000_000,
    seed: 10,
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

    /// An int, NULL one time in ten.
    fn int(&mut self, n: u64) -> String {
        if self.below(10) == 0 {
            "NULL".into()
        } else {
            self.below(n).to_string()
        }
    }
}

fn exec(d: &Database, sql: &str) {
    let mut st = d
        .prepare(Source::sql(sql))
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    while st.step().unwrap_or_else(|e| panic!("{sql}: {e}")) {}
}

/// The rows of a query, sorted, and the hash batches of the run.
fn rows(d: &Database, sql: &str) -> (Vec<String>, u64) {
    let mut st = d
        .prepare(Source::sql(sql))
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut out = Vec::new();
    while st.step().unwrap_or_else(|e| panic!("{sql}: {e}")) {
        out.push(format!("{:?}", st.row()));
    }
    out.sort();
    let s = st.stats().unwrap_or_default();
    (out, s.hash_batches)
}

fn load(d: &Database) {
    exec(d, "CREATE TABLE a (id int PRIMARY KEY, x int, s text)");
    exec(d, "CREATE TABLE b (id int PRIMARY KEY, a_id int, y int)");
    exec(d, "CREATE INDEX b_a ON b (a_id)");
    exec(
        d,
        "CREATE TABLE c (k int, v int, w text, PRIMARY KEY (k, v))",
    );
    exec(d, "CREATE INDEX c_w ON c (w, v)");
    let mut r = Rng(15);
    for i in 0..100 {
        let s = ["'p'", "'q'", "'r'", "NULL"][r.below(4) as usize];
        exec(
            d,
            &format!("INSERT INTO a VALUES ({i}, {}, {s})", r.int(20)),
        );
    }
    for i in 0..200 {
        // Skewed: half of b points at a row 7.
        let a = if r.below(2) == 0 {
            "7".into()
        } else {
            r.int(110)
        };
        exec(
            d,
            &format!("INSERT INTO b VALUES ({i}, {a}, {})", r.int(50)),
        );
    }
    let mut seen = std::collections::HashSet::new();
    while seen.len() < 150 {
        let (k, v) = (r.below(20), r.below(40));
        if seen.insert((k, v)) {
            let w = ["'p'", "'q'", "'s'", "NULL"][r.below(4) as usize];
            exec(d, &format!("INSERT INTO c VALUES ({k}, {v}, {w})"));
        }
    }
}

const QUERIES: &[&str] = &[
    "SELECT a.id, b.id FROM a, b WHERE b.a_id = a.id",
    "SELECT a.id, b.y FROM a JOIN b ON b.a_id = a.id WHERE a.x = 3",
    "SELECT a.s, b.id FROM b JOIN a ON a.id = b.a_id WHERE b.y < 10",
    "SELECT a.id, c.v FROM a JOIN c ON c.k = a.x WHERE c.v >= 5 AND c.v < 30",
    "SELECT a.id, c.k FROM a, c WHERE c.w = a.s AND c.k = a.id % 20",
    "SELECT b.id, c.v FROM b, c WHERE c.k = b.y AND c.v = b.a_id",
    "SELECT a.id, b.id, c.v FROM a, b, c WHERE b.a_id = a.id AND c.k = a.x",
    "SELECT count(*), sum(b.y) FROM a, b, c WHERE b.a_id = a.id AND c.k = b.y \
     AND a.s = 'p'",
    "SELECT a.x, count(*) FROM a JOIN b ON b.a_id = a.id GROUP BY a.x",
    "SELECT a.id, b.id FROM a, b WHERE a.x = b.y AND a.id < b.id AND b.id < 50",
    "SELECT a.id, b.id FROM a CROSS JOIN b WHERE a.id < 3 AND b.id < 4",
    "SELECT a1.id, a2.id FROM a AS a1, a AS a2 WHERE a1.x = a2.x AND a1.id < 40",
    "SELECT a.id, b.id FROM a, b WHERE b.a_id = a.id OR b.y = a.x",
    "SELECT b.id FROM b WHERE b.a_id > 30 AND b.a_id <= 60",
    "SELECT a.id FROM a WHERE a.id >= 90",
    "SELECT c.k, c.v FROM c WHERE c.k = 3 AND c.v > 20",
    "SELECT c.v FROM c WHERE c.w = 'p' AND c.v < 10",
    "SELECT a.id, b.id, c.k FROM c, b, a WHERE c.k = b.y AND b.a_id = a.id \
     AND c.w IS NOT NULL",
];

/// Range queries, and the same with the column hidden in an expression
/// (`+ 0`), which no access can use: the same rows, found by a scan.
const RANGES: &[(&str, &str)] = &[
    (
        "SELECT id FROM a WHERE id > 5 AND id <= 50",
        "SELECT id FROM a WHERE id + 0 > 5 AND id + 0 <= 50",
    ),
    (
        "SELECT id FROM b WHERE a_id >= 7 AND a_id < 9",
        "SELECT id FROM b WHERE a_id + 0 >= 7 AND a_id + 0 < 9",
    ),
    (
        "SELECT id FROM b WHERE a_id < 3",
        "SELECT id FROM b WHERE a_id + 0 < 3",
    ),
    (
        "SELECT k, v FROM c WHERE k = 5 AND v >= 10",
        "SELECT k, v FROM c WHERE k + 0 = 5 AND v + 0 >= 10",
    ),
];

#[test]
fn every_join_method_gives_the_same_rows() {
    let vfs = MemVfs::new();
    let d = Database::open_with(
        &vfs,
        Path::new("j.db"),
        Options::default(),
        Box::new(HOST),
    )
    .unwrap();
    load(&d);
    let mut spilled = 0;
    for analyzed in [false, true] {
        if analyzed {
            exec(&d, "ANALYZE");
        }
        for q in QUERIES {
            d.set_join_methods(false, true, false);
            d.set_sort_memory(None);
            let (want, _) = rows(&d, q);
            assert!(!want.is_empty(), "{q}: no rows to compare");
            for m in 0..8u8 {
                d.set_join_methods(m & 1 != 0, m & 2 != 0, m & 4 != 0);
                for mem in [None, Some(512)] {
                    d.set_sort_memory(mem);
                    let (got, batches) = rows(&d, q);
                    assert_eq!(
                        got, want,
                        "{q}: methods {m:03b}, memory {mem:?}"
                    );
                    if batches > 1 {
                        spilled += 1;
                    }
                }
            }
        }
        d.set_join_methods(true, true, true);
        d.set_sort_memory(None);
        for (q, scan) in RANGES {
            assert_eq!(rows(&d, q).0, rows(&d, scan).0, "{q}");
        }
    }
    assert!(spilled > 0, "no hash table spilled");
    println!(
        "{} joins, 8 method mixes, 2 memory sizes, before and after ANALYZE; {spilled} runs spilled",
        QUERIES.len()
    );
}

#[test]
fn analyze_writes_platodb_stat() {
    let vfs = MemVfs::new();
    let d = Database::open_with(
        &vfs,
        Path::new("s.db"),
        Options::default(),
        Box::new(HOST),
    )
    .unwrap();
    load(&d);
    exec(&d, "ANALYZE b");
    let (r, _) = rows(
        &d,
        "SELECT col, rows, distinct_values, common_values FROM platodb_stat",
    );
    assert_eq!(r.len(), 3, "{r:?}");
    assert!(
        r.iter()
            .any(|l| l.contains("\"a_id\"") && l.contains("Text(\"7, ")),
        "{r:?}"
    );
    // Half of b points at a row 7: the most common value, first.
    // A second ANALYZE replaces the rows, not adds to them.
    exec(&d, "ANALYZE");
    let (r, _) = rows(&d, "SELECT tbl FROM platodb_stat");
    assert_eq!(r.len(), 3 + 3 + 3, "{r:?}");
    assert_eq!(
        rows(&d, "SELECT count(*) FROM platodb_stat WHERE tbl = 'b'").0,
        ["[Int(3)]"]
    );
}
