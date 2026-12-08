//! Chapter 24: property tests with proptest. Each states a rule that
//! must hold for every input of a kind, lets proptest make the inputs
//! (256 cases a property by default; PROPTEST_CASES for more), and, when
//! one fails, shrinks it: proptest makes the failing input smaller step
//! by step, keeping each step that still fails, and reports the last.
//!
//! The rules here are metamorphic: two ways to the same answer. An index
//! is only a faster way to the rows, and a sort that spills to scratch
//! files only a way to sort more rows than memory holds.
//! (Native only: proptest is not built for the wasm targets.)
#![cfg(not(target_family = "wasm"))]
use platodb::{Database, Fixed, Options, Source, Value};
use platodb_conformance::{HOST, SuiteHost};
use platodb_store::MemVfs;
use proptest::prelude::*;
use std::path::Path;

fn open(host: Box<dyn platodb::Host>) -> Database {
    let vfs = MemVfs::new();
    Database::open_with(&vfs, Path::new("p.db"), Options::default(), host)
        .expect("a database in memory")
}

/// Rows as text, floats by their bits: -0.0 and 0.0 differ here, as
/// they do in a stored row (spec 2.1.4).
fn run(db: &Database, sql: &str) -> Vec<String> {
    let mut st = db.prepare(Source::sql(sql)).expect(sql);
    let mut out = Vec::new();
    while st.step().expect(sql) {
        let cells: Vec<String> = st
            .row()
            .iter()
            .map(|v| match v {
                Value::Float(f) => format!("float {:#x}", f.to_bits()),
                v => v.to_string(),
            })
            .collect();
        out.push(cells.join(" | "));
    }
    out
}

fn float_sql(f: f64) -> String {
    if f.is_nan() {
        "CAST('NaN' AS float)".into()
    } else {
        format!("({f:?})")
    }
}

/// A row of t: a small int, a float that may be -0.0 or NaN, a text.
fn row() -> impl Strategy<Value = (i8, Option<f64>, Option<String>)> {
    let float = prop_oneof![
        Just(0.0),
        Just(-0.0),
        Just(1.5),
        Just(-2.25),
        Just(f64::NAN),
        any::<f64>().prop_filter("finite", |f| f.is_finite()),
    ];
    (
        -5i8..5,
        proptest::option::of(float),
        proptest::option::of("[a-c]{0,3}"),
    )
}

fn load(db: &Database, rows: &[(i8, Option<f64>, Option<String>)]) {
    run(
        db,
        "CREATE TABLE t (id int PRIMARY KEY, a int, b float, c text)",
    );
    for (i, (a, b, c)) in rows.iter().enumerate() {
        let b = b.map_or("NULL".into(), float_sql);
        let c = c.as_ref().map_or("NULL".into(), |s| format!("'{s}'"));
        run(db, &format!("INSERT INTO t VALUES ({i}, {a}, {b}, {c})"));
    }
}

proptest! {
    #![proptest_config(ProptestConfig {
        failure_persistence: None,
        ..ProptestConfig::default()
    })]

    /// The same query, before and after CREATE INDEX: the same rows,
    /// bit for bit, in the same order.
    #[test]
    fn an_index_changes_no_answer(
        rows in proptest::collection::vec(row(), 0..40),
        lo in -6i8..6,
        width in 0i8..6,
    ) {
        let db = open(Box::new(HOST));
        load(&db, &rows);
        let q = format!(
            "SELECT id, b FROM t WHERE a BETWEEN {lo} AND {} ORDER BY id",
            lo + width
        );
        let before = run(&db, &q);
        run(&db, "CREATE INDEX t_ab ON t (a, b)");
        run(&db, "CREATE INDEX t_c ON t (c)");
        prop_assert_eq!(&before, &run(&db, &q), "{}", q);
        let q = "SELECT c, b FROM t WHERE c >= 'b' ORDER BY id";
        let db2 = open(Box::new(HOST));
        load(&db2, &rows);
        prop_assert_eq!(run(&db2, q), run(&db, q), "{}", q);
    }

    /// ORDER BY with 4,096 bytes of sort memory (the sorter spills and
    /// merges, chapter 14) and with the default memory (it does not):
    /// the same rows in the same order.
    #[test]
    fn a_spilled_sort_is_the_same_sort(
        rows in proptest::collection::vec(row(), 0..400),
    ) {
        let small = open(Box::new(SuiteHost(Fixed { fuel: 1 << 32, ..HOST })));
        let big = open(Box::new(Fixed { fuel: 1 << 32, ..HOST }));
        load(&small, &rows);
        load(&big, &rows);
        for q in [
            "SELECT c, b, id FROM t ORDER BY c DESC NULLS LAST, b, id",
            "SELECT a, count(*), min(b) FROM t GROUP BY a ORDER BY a",
        ] {
            prop_assert_eq!(run(&small, q), run(&big, q), "{}", q);
        }
    }
}
