//! A runner for sqllogictest files (chapter 14): the test format SQLite
//! wrote to compare SQL engines, millions of queries with the answers
//! SQLite, PostgreSQL, MySQL and others agreed on.
//!
//! A file is records separated by blank lines. `statement ok` is a
//! statement that must succeed (`statement error`, one that must fail).
//! `query TYPES [SORT] [LABEL]` is a query, then `----`, then its answer:
//! one value a line, or, past the file's `hash-threshold`, the line `N
//! values hashing to MD5`. TYPES has a letter a column: `I` integer
//! (printed `%d`), `R` real (`%.3f`), `T` text (`(empty)` for ''). NULL is
//! `NULL` whatever the type. SORT is `nosort`, `rowsort` (the rows
//! sorted as strings) or `valuesort` (every value sorted alone), so an
//! answer does not depend on an order the query leaves open. `skipif X`
//! and `onlyif X` make the next record skip or need engine X; platodb
//! calls itself `platodb`, so `onlyif` records for others are skipped.
//!
//! The runner reports how many statements and queries gave the answer
//! the file holds, and the SQLSTATE of each one that failed.

use crate::HOST;
use platodb::Database;
use platodb_format::Value;
use platodb_store::{MemVfs, Options};
use platodb_vm::Fixed;
use std::collections::BTreeMap;
use std::path::Path;

/// What one file gave.
#[derive(Default)]
pub struct Tally {
    pub statements: u64,
    pub statements_ok: u64,
    pub queries: u64,
    pub queries_ok: u64,
    pub skipped: u64,
    /// Why records failed: a SQLSTATE, or `wrong` for a query whose
    /// answer differs, with a count and the first such record's text.
    pub why: BTreeMap<String, (u64, String)>,
}

impl Tally {
    fn fail(&mut self, why: String, sql: &str) {
        let e = self.why.entry(why).or_insert((0, sql.to_string()));
        e.0 += 1;
    }
}

/// A record's text: its lines up to a blank line.
struct Record<'a> {
    head: Vec<&'a str>,
    body: Vec<&'a str>,
}

fn records(src: &str) -> Vec<Record<'_>> {
    let mut out = Vec::new();
    let mut cur: Vec<&str> = Vec::new();
    for line in src.lines().chain(std::iter::once("")) {
        if line.trim().is_empty() {
            if !cur.is_empty() {
                let n = cur.iter().take_while(|l| is_condition(l)).count();
                out.push(Record {
                    head: cur[..n].to_vec(),
                    body: cur[n..].to_vec(),
                });
                cur.clear();
            }
        } else if !line.starts_with('#') {
            cur.push(line);
        }
    }
    out
}

fn is_condition(l: &str) -> bool {
    l.starts_with("skipif ") || l.starts_with("onlyif ")
}

/// Runs one file on a new database in memory.
pub fn run(src: &str) -> Result<Tally, String> {
    let vfs = MemVfs::new();
    // Big enough fuel for any query of these files; the clock and seed
    // of the suite.
    let host = Fixed {
        fuel: 1 << 40,
        ..HOST
    };
    let db = Database::open_with(
        &vfs,
        Path::new("slt.db"),
        Options::default(),
        Box::new(host),
    )
    .map_err(|e| e.to_string())?;
    let mut t = Tally::default();
    let mut threshold = 0usize;
    for r in records(src) {
        let skip = r.head.iter().any(|c| match c.split_once(' ') {
            Some(("skipif", db)) => db.trim() == "platodb",
            Some(("onlyif", db)) => db.trim() != "platodb",
            _ => false,
        });
        let Some(first) = r.body.first() else {
            continue;
        };
        let words: Vec<&str> = first.split_whitespace().collect();
        match words.as_slice() {
            ["hash-threshold", n] => {
                threshold =
                    n.parse().map_err(|_| format!("bad line: {first}"))?;
            }
            // `onlyif mssql` then `halt`: stop only if the condition
            // holds (chapter 24 met it in 6 files of the evidence part).
            ["halt"] if skip => {}
            ["halt"] => break,
            ["statement", kind] => {
                if skip {
                    t.skipped += 1;
                    continue;
                }
                let sql = r.body[1..].join("\n");
                t.statements += 1;
                match (exec(&db, &sql), *kind) {
                    (Ok(_), "ok") | (Err(_), "error") => t.statements_ok += 1,
                    (Err(code), _) => t.fail(code, &sql),
                    (Ok(_), _) => t.fail("no error".into(), &sql),
                }
            }
            ["query", types, rest @ ..] => {
                if skip {
                    t.skipped += 1;
                    continue;
                }
                let sort = rest.first().copied().unwrap_or("nosort");
                let dash = r.body.iter().position(|l| *l == "----");
                let end = dash.unwrap_or(r.body.len());
                let sql = r.body[1..end].join("\n");
                let want: Vec<&str> = match dash {
                    Some(d) => r.body[d + 1..].to_vec(),
                    None => Vec::new(),
                };
                t.queries += 1;
                match exec(&db, &sql) {
                    Err(code) => t.fail(code, &sql),
                    Ok(rows) => {
                        // An answer stored as a hash is compared as one,
                        // whatever the threshold (as sqllogictest's own
                        // runner does: select5.test sets none).
                        let hashed = want.len() == 1
                            && want[0].contains(" values hashing to ");
                        let got = answer(&rows, types, sort, threshold, hashed);
                        if got
                            .iter()
                            .map(String::as_str)
                            .eq(want.iter().copied())
                        {
                            t.queries_ok += 1;
                        } else {
                            t.fail("wrong".into(), &sql);
                        }
                    }
                }
            }
            _ => {
                return Err(format!(
                    "a record this runner does not know: {first}"
                ));
            }
        }
    }
    db.close().map_err(|e| e.to_string())?;
    Ok(t)
}

/// The rows of a statement, or the SQLSTATE of its error.
fn exec(db: &Database, sql: &str) -> Result<Vec<Vec<Value>>, String> {
    // Chapter 24: the SQLSTATE and what the message says, with numbers
    // as N, so that a large run can count why records fail: "0A000
    // subqueries", "42601 syntax error at or near "DISTINCT"".
    let code = |e: platodb::Error| {
        let c = e.code().unwrap_or("XX000").to_string();
        let m = e.to_string();
        let m = m.rsplit(&format!("{c}: ")).next().unwrap_or("");
        let m = m.lines().next().unwrap_or("");
        if c == "0A000" {
            let what = m.split(" is not").next().unwrap_or("");
            let what = what.split(" are not").next().unwrap_or("");
            return format!("0A000 {what}");
        }
        let mut why = String::new();
        for ch in m.chars() {
            if !ch.is_ascii_digit() {
                why.push(ch);
            } else if !why.ends_with('N') {
                why.push('N');
            }
        }
        format!("{c} {}", why.chars().take(60).collect::<String>())
    };
    let mut st = db.prepare(platodb::Source::sql(sql)).map_err(code)?;
    let mut rows = Vec::new();
    while st.step().map_err(code)? {
        rows.push(st.row().to_vec());
    }
    Ok(rows)
}

/// A value as sqllogictest prints it for a column of type `ty`.
fn format(v: &Value, ty: u8) -> String {
    let text = |s: &str| {
        if s.is_empty() {
            "(empty)".to_string()
        } else {
            s.chars()
                .map(|c| if (' '..='~').contains(&c) { c } else { '@' })
                .collect()
        }
    };
    match (v, ty) {
        (Value::Null, _) => "NULL".into(),
        (Value::Int(i), b'R') => format!("{:.3}", *i as f64),
        (Value::Int(i), _) => i.to_string(),
        (Value::Float(f), b'I') => (*f as i64).to_string(),
        (Value::Float(f), b'R') => format!("{f:.3}"),
        (Value::Float(f), _) => f.to_string(),
        (Value::Bool(b), b'R') => format!("{:.3}", *b as i64 as f64),
        (Value::Bool(b), _) => (*b as i64).to_string(),
        (Value::Text(s), b'I') => {
            s.trim().parse::<i64>().unwrap_or(0).to_string()
        }
        (Value::Text(s), b'R') => {
            format!("{:.3}", s.trim().parse::<f64>().unwrap_or(0.0))
        }
        (Value::Text(s), _) => text(s),
        (Value::Bytes(b), _) => text(&String::from_utf8_lossy(b)),
        (Value::Timestamp(t), _) => t.to_string(),
        (Value::Json(b), _) => {
            text(&platodb_format::json::to_text(b).unwrap_or_default())
        }
    }
}

/// The answer as the file holds it: the values in order, sorted as
/// `sort` says, or the line with their count and MD5.
fn answer(
    rows: &[Vec<Value>],
    types: &str,
    sort: &str,
    threshold: usize,
    hashed: bool,
) -> Vec<String> {
    let ty = types.as_bytes();
    let mut rows: Vec<Vec<String>> = rows
        .iter()
        .map(|r| {
            r.iter()
                .enumerate()
                .map(|(i, v)| format(v, ty.get(i).copied().unwrap_or(b'T')))
                .collect()
        })
        .collect();
    if sort == "rowsort" {
        rows.sort();
    }
    let mut values: Vec<String> = rows.into_iter().flatten().collect();
    if sort == "valuesort" {
        values.sort();
    }
    if hashed || (threshold > 0 && values.len() > threshold) {
        let mut all = Vec::new();
        for v in &values {
            all.extend_from_slice(v.as_bytes());
            all.push(b'\n');
        }
        return vec![format!(
            "{} values hashing to {}",
            values.len(),
            md5_hex(&all)
        )];
    }
    values
}

/// MD5 (RFC 1321), the hash sqllogictest files use for long answers.
pub fn md5_hex(data: &[u8]) -> String {
    const S: [u32; 64] = [
        7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 7, 12, 17, 22, 5, 9, 14,
        20, 5, 9, 14, 20, 5, 9, 14, 20, 5, 9, 14, 20, 4, 11, 16, 23, 4, 11, 16,
        23, 4, 11, 16, 23, 4, 11, 16, 23, 6, 10, 15, 21, 6, 10, 15, 21, 6, 10,
        15, 21, 6, 10, 15, 21,
    ];
    // K[i] = floor(2^32 * |sin(i + 1)|), listed: computed with the
    // platform's sin, a build could differ in one bit (chapter 11).
    const K: [u32; 64] = [
        0xd76a_a478,
        0xe8c7_b756,
        0x2420_70db,
        0xc1bd_ceee,
        0xf57c_0faf,
        0x4787_c62a,
        0xa830_4613,
        0xfd46_9501,
        0x6980_98d8,
        0x8b44_f7af,
        0xffff_5bb1,
        0x895c_d7be,
        0x6b90_1122,
        0xfd98_7193,
        0xa679_438e,
        0x49b4_0821,
        0xf61e_2562,
        0xc040_b340,
        0x265e_5a51,
        0xe9b6_c7aa,
        0xd62f_105d,
        0x0244_1453,
        0xd8a1_e681,
        0xe7d3_fbc8,
        0x21e1_cde6,
        0xc337_07d6,
        0xf4d5_0d87,
        0x455a_14ed,
        0xa9e3_e905,
        0xfcef_a3f8,
        0x676f_02d9,
        0x8d2a_4c8a,
        0xfffa_3942,
        0x8771_f681,
        0x6d9d_6122,
        0xfde5_380c,
        0xa4be_ea44,
        0x4bde_cfa9,
        0xf6bb_4b60,
        0xbebf_bc70,
        0x289b_7ec6,
        0xeaa1_27fa,
        0xd4ef_3085,
        0x0488_1d05,
        0xd9d4_d039,
        0xe6db_99e5,
        0x1fa2_7cf8,
        0xc4ac_5665,
        0xf429_2244,
        0x432a_ff97,
        0xab94_23a7,
        0xfc93_a039,
        0x655b_59c3,
        0x8f0c_cc92,
        0xffef_f47d,
        0x8584_5dd1,
        0x6fa8_7e4f,
        0xfe2c_e6e0,
        0xa301_4314,
        0x4e08_11a1,
        0xf753_7e82,
        0xbd3a_f235,
        0x2ad7_d2bb,
        0xeb86_d391,
    ];
    let mut msg = data.to_vec();
    let bits = (data.len() as u64).wrapping_mul(8);
    msg.push(0x80);
    while msg.len() % 64 != 56 {
        msg.push(0);
    }
    msg.extend_from_slice(&bits.to_le_bytes());
    let mut h: [u32; 4] = [0x6745_2301, 0xefcd_ab89, 0x98ba_dcfe, 0x1032_5476];
    for chunk in msg.chunks(64) {
        let m: Vec<u32> = chunk
            .chunks(4)
            .map(|w| u32::from_le_bytes([w[0], w[1], w[2], w[3]]))
            .collect();
        let [mut a, mut b, mut c, mut d] = h;
        for i in 0..64 {
            let (f, g) = match i / 16 {
                0 => ((b & c) | (!b & d), i),
                1 => ((d & b) | (!d & c), (5 * i + 1) % 16),
                2 => (b ^ c ^ d, (3 * i + 5) % 16),
                _ => (c ^ (b | !d), (7 * i) % 16),
            };
            let f = f.wrapping_add(a).wrapping_add(K[i]).wrapping_add(m[g]);
            a = d;
            d = c;
            c = b;
            b = b.wrapping_add(f.rotate_left(S[i]));
        }
        h[0] = h[0].wrapping_add(a);
        h[1] = h[1].wrapping_add(b);
        h[2] = h[2].wrapping_add(c);
        h[3] = h[3].wrapping_add(d);
    }
    h.iter()
        .flat_map(|x| x.to_le_bytes())
        .map(|b| format!("{b:02x}"))
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn md5_of_rfc_1321_examples() {
        assert_eq!(md5_hex(b""), "d41d8cd98f00b204e9800998ecf8427e");
        assert_eq!(md5_hex(b"abc"), "900150983cd24fb0d6963f7d28e17f72");
        assert_eq!(
            md5_hex(b"12345678901234567890123456789012345678901234567890123456789012345678901234567890"),
            "57edf4a22be3c955ac49da2e2107b67a"
        );
    }
}
