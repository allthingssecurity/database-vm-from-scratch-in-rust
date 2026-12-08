//! Chapter 19: a table's column copy against its rows.
//!
//! Random statements (inserts, updates that move keys or not, deletes,
//! NULLs, floats with -0.0 and NaN, long and short text) write a table
//! with a column copy; after each batch `check_indexes` must find the
//! copy equal to the rows, and random queries (aggregates, batch
//! filters, filters row by row, ORDER BY, LIMIT) must give the same
//! answer read from the copy and read from the rows, errors included.
//! Then the layout statements, the policy, and what the verifier and
//! the run refuse.
use platodb::{Database, Fixed, Options, Source};
use platodb_store::MemVfs;
use std::path::Path;

const HOST: Fixed = Fixed {
    now: 1_796_169_600_000_000,
    seed: 19,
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
        Path::new("c.db"),
        Options::default(),
        Box::new(HOST),
    )
    .expect("open")
}

fn exec(d: &Database, sql: &str) -> Result<(), String> {
    let mut st = d.prepare(Source::sql(sql)).map_err(|e| e.to_string())?;
    while st.step().map_err(|e| e.to_string())? {}
    Ok(())
}

/// A query's rows (or its error code), and the stats of the run.
fn query(
    d: &Database,
    sql: &str,
) -> (Result<Vec<String>, String>, platodb::Stats) {
    let mut st = match d.prepare(Source::sql(sql)) {
        Ok(st) => st,
        Err(e) => {
            return (
                Err(e.code().unwrap_or("?").to_string()),
                Default::default(),
            );
        }
    };
    let mut out = Vec::new();
    loop {
        match st.step() {
            Ok(true) => out.push(format!("{:?}", st.row())),
            Ok(false) => break,
            Err(e) => {
                return (
                    Err(e.code().unwrap_or("?").to_string()),
                    Default::default(),
                );
            }
        }
    }
    (Ok(out), st.stats().unwrap_or_default())
}

fn value(r: &mut Rng, col: usize) -> String {
    if r.below(8) == 0 {
        return "NULL".into();
    }
    match col {
        // a: small ints, so groups have runs and repeats
        0 => format!("{}", r.below(50) as i64 - 10),
        // f: floats, with the two zeros and NaN
        1 => match r.below(12) {
            0 => "-0.0".into(),
            1 => "0.0".into(),
            2 => "CAST('NaN' AS float)".into(),
            _ => format!("{}.5", r.below(1000) as i64 - 500),
        },
        // s: a few words, now and then a long one
        2 => match r.below(20) {
            0 => format!("'{}'", "x".repeat(300 + r.below(200) as usize)),
            _ => format!(
                "'{}'",
                ["red", "green", "blue", "", "Red"][r.below(5) as usize]
            ),
        },
        // big: ints near the ends of the range, for sums that overflow
        _ => match r.below(10) {
            0 => "9223372036854775000".into(),
            1 => "-9223372036854775000".into(),
            _ => format!("{}", r.below(1_000_000)),
        },
    }
}

fn statement(r: &mut Rng) -> String {
    let id = |r: &mut Rng| r.below(3000);
    match r.below(10) {
        0..5 => {
            let rows: Vec<String> = (0..1 + r.below(40))
                .map(|_| {
                    format!(
                        "({}, {}, {}, {}, {})",
                        id(r),
                        value(r, 0),
                        value(r, 1),
                        value(r, 2),
                        value(r, 3)
                    )
                })
                .collect();
            format!("INSERT INTO t VALUES {}", rows.join(", "))
        }
        5 => format!(
            "UPDATE t SET a = {} WHERE a = {}",
            value(r, 0),
            value(r, 0)
        ),
        6 => format!(
            "UPDATE t SET s = {}, f = {} WHERE id < {}",
            value(r, 2),
            value(r, 1),
            id(r)
        ),
        // Moves keys: rows leave their group and join another.
        7 => format!(
            "UPDATE t SET id = id + {} WHERE a = {}",
            1 + r.below(500),
            value(r, 0)
        ),
        8 => {
            let k = id(r);
            format!(
                "DELETE FROM t WHERE id BETWEEN {k} AND {}",
                k + r.below(400)
            )
        }
        _ => format!("DELETE FROM t WHERE s = {}", value(r, 2)),
    }
}

fn random_query(r: &mut Rng) -> String {
    let col = |r: &mut Rng| ["id", "a", "f", "s", "big"][r.below(5) as usize];
    let lit = |r: &mut Rng, c: &str| match c {
        "id" => format!("{}", r.below(3500)),
        "a" => value(r, 0),
        "f" => value(r, 1),
        "s" => value(r, 2),
        _ => value(r, 3),
    };
    let mut conds = Vec::new();
    for _ in 0..r.below(3) {
        let c = col(r);
        let op = ["=", "<", "<=", ">", ">=", "<>"][r.below(6) as usize];
        conds.push(format!("{c} {op} {}", lit(r, c)));
    }
    if r.below(6) == 0 {
        conds.push("a IS NULL".into());
    }
    if r.below(6) == 0 {
        conds.push("a + 1 > 5".into());
    }
    let w = if conds.is_empty() {
        String::new()
    } else {
        format!(" WHERE {}", conds.join(" AND "))
    };
    match r.below(4) {
        0 | 1 => {
            let c = ["a", "f", "big", "id", "s"][r.below(5) as usize];
            let num = c != "s";
            let mut aggs = vec!["count(*)".to_string(), format!("count({c})")];
            aggs.push(format!("min({c})"));
            aggs.push(format!("max({c})"));
            if num {
                aggs.push(format!("sum({c})"));
                aggs.push(format!("avg({c})"));
            }
            format!("SELECT {} FROM t{w}", aggs.join(", "))
        }
        2 => format!(
            "SELECT a, count(*), sum(big) FROM t{w} GROUP BY a ORDER BY a"
        ),
        _ => {
            let lim = if r.below(3) == 0 { " LIMIT 7" } else { "" };
            format!("SELECT id, a, f, s FROM t{w} ORDER BY id{lim}")
        }
    }
}

#[test]
fn a_column_copy_answers_as_the_rows_do() {
    let vfs = MemVfs::new();
    let d = open(&vfs);
    exec(
        &d,
        "CREATE TABLE t (id int PRIMARY KEY, a int, f float, s text, big int) \
         WITH (layout = columnar)",
    )
    .unwrap();
    let mut r = Rng(19);
    let (mut queries, mut by_columns, mut folded, mut skips) = (0, 0, 0, 0u64);
    for batch in 0..40 {
        for _ in 0..12 {
            let _ = exec(&d, &statement(&mut r));
        }
        let lines = d.check_indexes().unwrap();
        assert!(lines.iter().all(|l| l.1), "batch {batch}: {lines:?}");
        assert!(
            lines
                .iter()
                .any(|l| l.0.starts_with("column copy t_columns"))
        );
        for _ in 0..25 {
            let q = random_query(&mut r);
            d.set_column_scans(true);
            let (a, sa) = query(&d, &q);
            d.set_column_scans(false);
            let (b, sb) = query(&d, &q);
            assert_eq!(a, b, "batch {batch}: {q}");
            assert_eq!(sb.groups, 0, "{q}");
            queries += 1;
            if sa.groups > 0 {
                by_columns += 1;
                skips += sa.zone_skips;
                if sa.steps < sb.steps / 4 {
                    folded += 1;
                }
            }
        }
    }
    println!(
        "{queries} queries both ways, {by_columns} read the copy ({folded} \
         in a quarter of the instructions or less), {skips} filters \
         answered by zone maps"
    );
    assert!(by_columns > queries / 2);
    assert!(skips > 0);
}

#[test]
fn layouts_are_kept_built_and_dropped() {
    let vfs = MemVfs::new();
    let d = open(&vfs);
    exec(&d, "CREATE TABLE t (id int PRIMARY KEY, a int)").unwrap();
    exec(&d, "INSERT INTO t VALUES (1, 10), (2, 20), (3, NULL)").unwrap();
    let ks = |d: &Database| -> Vec<String> {
        d.keyspaces().unwrap().into_iter().map(|k| k.name).collect()
    };
    assert!(!ks(&d).contains(&"t_columns".to_string()));
    exec(&d, "ALTER TABLE t SET (layout = columnar)").unwrap();
    assert!(ks(&d).contains(&"t_columns".to_string()));
    let (rows, st) = query(&d, "SELECT sum(a), count(*) FROM t");
    assert_eq!(rows.unwrap(), ["[Int(30), Int(3)]"]);
    assert_eq!(st.groups, 1);
    // The definition keeps the layout; a table read back has it.
    let def = d
        .keyspaces()
        .unwrap()
        .into_iter()
        .find(|k| k.name == "t")
        .and_then(|k| k.table)
        .unwrap();
    assert!(def.ends_with("WITH (layout = columnar)"), "{def}");
    // Not a table, and not writable but through its table.
    let (e, _) = query(&d, "SELECT * FROM t_columns");
    assert_eq!(e.unwrap_err(), "42809");
    let e = exec(&d, "INSERT INTO t_columns VALUES (1)").unwrap_err();
    assert!(e.contains("42809"), "{e}");
    let e = exec(&d, "ALTER TABLE t SET (layout = sideways)").unwrap_err();
    assert!(e.contains("22023"), "{e}");
    exec(&d, "ALTER TABLE t SET (layout = rows)").unwrap();
    assert!(!ks(&d).contains(&"t_columns".to_string()));
    exec(&d, "ALTER TABLE t SET (layout = columnar)").unwrap();
    exec(&d, "DROP TABLE t").unwrap();
    assert!(!ks(&d).contains(&"t_columns".to_string()), "{:?}", ks(&d));
    // A key-value program may not write a copy's keyspace.
    exec(
        &d,
        "CREATE TABLE u (id int PRIMARY KEY) WITH (layout = columnar)",
    )
    .unwrap();
    let asm = ".program w\n.reg r0 bytes\n.reg r1 bytes\n.const k0 x'00'\n\
               .cursor c0 u_columns write\n\n\
               begin write\nopen c0\nload r0, k0\nload r1, k0\n\
               put c0, r0, r1\ncommit\nhalt\n";
    let e = exec_asm(&d, asm).unwrap_err();
    assert!(e.contains("42809"), "{e}");
}

fn exec_asm(d: &Database, asm: &str) -> Result<(), String> {
    let mut st = d.prepare(asm).map_err(|e| e.to_string())?;
    while st.step().map_err(|e| e.to_string())? {}
    Ok(())
}

#[test]
fn the_policy_builds_a_copy_for_scans_and_drops_it_for_writes() {
    let vfs = MemVfs::new();
    let d = open(&vfs);
    exec(&d, "CREATE TABLE p (id int PRIMARY KEY, who int, n int)").unwrap();
    for i in 0..5 {
        let rows: Vec<String> = (0..1000)
            .map(|j| format!("({}, {}, {})", i * 1000 + j, j % 7, j))
            .collect();
        exec(&d, &format!("INSERT INTO p VALUES {}", rows.join(", "))).unwrap();
    }
    // Without statistics the planner guesses 1,000 rows: too few.
    for _ in 0..4 {
        query(&d, "SELECT sum(n) FROM p").0.unwrap();
    }
    assert!(d.take_notices().is_empty());
    exec(&d, "ANALYZE p").unwrap();
    let mut built = None;
    for i in 1..=4 {
        let (rows, st) = query(&d, "SELECT sum(n) FROM p WHERE who = 3");
        assert_eq!(rows.unwrap(), ["[Int(357500)]"]);
        let n = d.take_notices();
        if !n.is_empty() {
            built = Some(i);
            assert!(n[0].contains("built its column copy p_columns"), "{n:?}");
            // The scan that tipped it already reads the copy.
            assert!(st.groups > 0);
        }
    }
    // The 4 scans before ANALYZE count too, and so do the 5 inserts:
    // the second scan after it is the first to outnumber the writes.
    assert_eq!(built, Some(2));
    // Writes take over: the 2 scans after the build allow 8 writes; the
    // 9th is more than 4 per scan, and the copy goes.
    let mut dropped = None;
    for i in 1..=20 {
        exec(&d, &format!("UPDATE p SET n = n + 1 WHERE id = {i}")).unwrap();
        if !d.take_notices().is_empty() {
            dropped = Some(i);
            break;
        }
    }
    assert_eq!(dropped, Some(9));
    let (rows, st) = query(&d, "SELECT sum(n) FROM p WHERE who = 3");
    assert_eq!(rows.unwrap(), ["[Int(357501)]"]);
    assert_eq!(st.groups, 0);
    // A table that says rows is never given a copy.
    exec(&d, "ALTER TABLE p SET (layout = rows)").unwrap();
    for _ in 0..6 {
        query(&d, "SELECT sum(n) FROM p").0.unwrap();
    }
    assert!(d.take_notices().is_empty());
}

#[test]
fn the_verifier_keeps_column_cursors_to_their_instructions() {
    use platodb_vm::{assemble, verify};
    let head = ".program c\n.reg r0 int\n.reg r1 bytes\n.const k0 x'00'\n\
                .cursor c0 t_columns columns\n.cursor c1 t read\n\n";
    let verdict =
        |body: &str| match verify(&assemble(&format!("{head}{body}")).unwrap())
        {
            Ok(_) => "ok".to_string(),
            Err(e) => format!("{} {}", e.code, e.msg),
        };
    // A loop over groups, and over each group's rows.
    let good = "begin read\nopen c0\nfirst c0, L9\nL3: sel_count r0, c0\n\
                row_first c0, L8\nL5: col r0, c0, 1\nrow_next c0, L5\nnop\n\
                L8: next c0, L3\nL9: halt\n";
    assert_eq!(verdict(good), "ok");
    // `col` outside the row loop: maybe on no row.
    let bad = "begin read\nopen c0\nfirst c0, L5\nL3: col r0, c0, 1\n\
               next c0, L3\nL5: halt\n";
    let v = verdict(bad);
    assert!(v.starts_with("24000") && v.contains("not on a row"), "{v}");
    // A column instruction on a keyspace cursor, a keyspace one on a
    // column cursor.
    let v = verdict(
        "begin read\nopen c1\nfirst c1, L4\nsel_count r0, c1\nL4: halt\n",
    );
    assert!(
        v.starts_with("42809") && v.contains("not a column cursor"),
        "{v}"
    );
    let v =
        verdict("begin read\nopen c0\nfirst c0, L4\nkey r1, c0\nL4: halt\n");
    assert!(
        v.starts_with("42809") && v.contains("is a column cursor"),
        "{v}"
    );
    // Writes need a write transaction.
    let v =
        verdict("begin read\nopen c0\nload r1, k0\ncol_put c0, r1, r1\nhalt\n");
    assert!(v.starts_with("25006"), "{v}");
    // A program does not scan the copy it writes.
    let v = verdict(
        "begin write\nopen c0\nload r1, k0\ncol_put c0, r1, r1\nfirst c0, L6\n\
         L6: halt\n",
    );
    assert!(v.starts_with("42P13"), "{v}");
}
