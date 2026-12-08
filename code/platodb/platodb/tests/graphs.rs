//! Chapter 17: a graph pattern finds the rows of the join it stands for.
//! Random graphs (with cycles, self-loops and skewed degrees), a list of
//! patterns each with the joins of plain SQL that mean the same, and
//! every pattern run with `expand` and with its reference program, with
//! plenty of sort memory and with so little that the sorters spill: the
//! rows, sorted, must be the joins' rows.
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
}

fn exec(d: &Database, sql: &str) {
    let mut st = d
        .prepare(Source::sql(sql))
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    while st.step().unwrap_or_else(|e| panic!("{sql}: {e}")) {}
}

/// The rows of a query, sorted, and the edges `expand` copied.
fn rows(d: &Database, sql: &str) -> (Vec<String>, u64) {
    let mut st = d
        .prepare(Source::sql(sql))
        .unwrap_or_else(|e| panic!("{sql}: {e}"));
    let mut out = Vec::new();
    while st.step().unwrap_or_else(|e| panic!("{sql}: {e}")) {
        out.push(format!("{:?}", st.row()));
    }
    out.sort();
    (out, st.stats().unwrap_or_default().edges)
}

const USERS: u64 = 60;

fn load(d: &Database, seed: u64) {
    exec(
        d,
        "CREATE TABLE users (id int PRIMARY KEY, name text, city text)",
    );
    exec(
        d,
        "CREATE TABLE follows (src int, dst int, since int, \
         PRIMARY KEY (src, dst))",
    );
    let mut r = Rng(seed);
    for i in 0..USERS {
        let city = ["'p'", "'q'", "'r'"][r.below(3) as usize];
        exec(
            d,
            &format!("INSERT INTO users VALUES ({i}, 'u{i}', {city})"),
        );
    }
    let mut seen = std::collections::HashSet::new();
    while seen.len() < 300 {
        // Skewed: a third of the edges start at the first five users.
        let src = if r.below(3) == 0 {
            r.below(5)
        } else {
            r.below(USERS)
        };
        let dst = r.below(USERS);
        if seen.insert((src, dst)) {
            exec(
                d,
                &format!(
                    "INSERT INTO follows VALUES ({src}, {dst}, {})",
                    2000 + r.below(30)
                ),
            );
        }
    }
    exec(d, "CREATE GRAPH social EDGE follows FROM users TO users");
}

/// A pattern, and joins whose rows together are its rows.
const CASES: &[(&str, &[&str])] = &[
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 2)-[e]->(b) \
         COLUMNS (a.id, b.id AS b, e.since))",
        &["SELECT f.src, f.dst, f.since FROM follows f WHERE f.src = 2"],
    ),
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 7)<-[e]-(b) \
         COLUMNS (b.id, e.since))",
        &["SELECT f.src, f.since FROM follows f WHERE f.dst = 7"],
    ),
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 1)->(b)->\
         (c WHERE c.city = 'p') COLUMNS (b.id, c.name))",
        &[
            "SELECT f1.dst, u.name FROM follows f1, follows f2, users u \
           WHERE f1.src = 1 AND f2.src = f1.dst AND u.id = f2.dst \
           AND u.city = 'p'",
        ],
    ),
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 3)-[IS \
         follows]->{1,3}(b) COLUMNS (b.id, b.city))",
        &[
            "SELECT u.id, u.city FROM follows f1, users u WHERE f1.src = 3 \
             AND u.id = f1.dst",
            "SELECT u.id, u.city FROM follows f1, follows f2, users u \
             WHERE f1.src = 3 AND f2.src = f1.dst AND u.id = f2.dst",
            "SELECT u.id, u.city FROM follows f1, follows f2, follows f3, \
             users u WHERE f1.src = 3 AND f2.src = f1.dst \
             AND f3.src = f2.dst AND u.id = f3.dst",
        ],
    ),
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 9)->{0,2}(b) \
         COLUMNS (b.id))",
        &[
            "SELECT id FROM users WHERE id = 9",
            "SELECT f1.dst FROM follows f1 WHERE f1.src = 9",
            "SELECT f2.dst FROM follows f1, follows f2 WHERE f1.src = 9 \
             AND f2.src = f1.dst",
        ],
    ),
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 11)<-{2}(b) \
         COLUMNS (b.id))",
        &[
            "SELECT f2.src FROM follows f1, follows f2 WHERE f1.dst = 11 \
           AND f2.dst = f1.src",
        ],
    ),
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a)->(b)->(c)->(a) COLUMNS \
         (a.id, b.id AS b, c.id AS c))",
        &[
            "SELECT f1.src, f2.src, f3.src FROM follows f1, follows f2, \
           follows f3 WHERE f2.src = f1.dst AND f3.src = f2.dst \
           AND f1.src = f3.dst",
        ],
    ),
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.city = 'q')-[e]->\
         (b WHERE b.city = 'r') WHERE e.since < 2010 COLUMNS (a.name, b.name \
         AS b))",
        &[
            "SELECT u.name, v.name FROM users u, follows f, users v WHERE \
           u.city = 'q' AND f.src = u.id AND v.id = f.dst AND v.city = 'r' \
           AND f.since < 2010",
        ],
    ),
    (
        "SELECT * FROM GRAPH_TABLE (social MATCH (a)-[e]->(b WHERE b.id = 4) \
         COLUMNS (a.name, e.since))",
        &[
            "SELECT u.name, f.since FROM follows f, users u WHERE f.dst = 4 \
           AND u.id = f.src",
        ],
    ),
    (
        "SELECT n, count(*) FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 0)\
         ->{2}(b) COLUMNS (b.id AS n)) g GROUP BY n",
        &["SELECT f2.dst, count(*) FROM follows f1, follows f2 WHERE \
           f1.src = 0 AND f2.src = f1.dst GROUP BY f2.dst"],
    ),
];

#[test]
fn patterns_give_the_rows_of_their_joins() {
    let mut runs = 0;
    for seed in [17, 1717, 171717] {
        let vfs = MemVfs::new();
        let d = Database::open_with(
            &vfs,
            Path::new("g.db"),
            Options::default(),
            Box::new(HOST),
        )
        .unwrap();
        load(&d, seed);
        for (pattern, joins) in CASES {
            d.set_reference_intrinsics(false);
            d.set_sort_memory(None);
            let mut want = Vec::new();
            for j in *joins {
                want.extend(rows(&d, j).0);
            }
            want.sort();
            assert!(!want.is_empty(), "{pattern}: no rows to compare");
            for reference in [false, true] {
                d.set_reference_intrinsics(reference);
                for mem in [None, Some(512)] {
                    d.set_sort_memory(mem);
                    let (got, edges) = rows(&d, pattern);
                    assert_eq!(
                        got, want,
                        "seed {seed}: {pattern}: reference {reference}, \
                         memory {mem:?}"
                    );
                    // The reference program counts no edges: it has no
                    // `expand` left.
                    assert_eq!(edges > 0, !reference, "{pattern}");
                    runs += 1;
                }
            }
        }
    }
    println!(
        "{} patterns, 3 graphs, 2 ways, 2 memory sizes: {runs} runs, the \
         rows of their joins",
        CASES.len()
    );
}

/// A long walk on a dense graph runs out of fuel: `expand` pays for
/// every edge it copies, and the run stops with 54000.
#[test]
fn a_walk_pays_fuel_for_every_edge() {
    let vfs = MemVfs::new();
    let small = Fixed {
        fuel: 20_000,
        ..HOST
    };
    let d = Database::open_with(
        &vfs,
        Path::new("f.db"),
        Options::default(),
        Box::new(small),
    )
    .unwrap();
    load(&d, 17);
    let q = "SELECT count(*) FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 0)\
             ->{1,4}(b) COLUMNS (b.id))";
    for reference in [false, true] {
        d.set_reference_intrinsics(reference);
        let mut st = d.prepare(Source::sql(q)).unwrap();
        let e = loop {
            match st.step() {
                Ok(true) => continue,
                Ok(false) => panic!("{q}: finished within its fuel"),
                Err(e) => break e,
            }
        };
        assert_eq!(e.code(), Some("54000"), "{e}");
    }
}
