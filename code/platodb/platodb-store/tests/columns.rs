//! Chapter 19: a column copy against its keyspace. Random puts and
//! deletes go to a table's tree and, through `columns::put_row` and
//! `delete_row`, to its copy; after each batch the copy's rows, read back
//! from its chunks, must be the tree's, byte for byte, and every rule of
//! spec 5.7 must hold (`columns::rows` checks them). Small groups appear
//! (deletes), big ones split (inserts in the middle), and a copy built in
//! one pass must give the same rows.
use platodb_format::{Value, key, row};
use platodb_store::columns::{self, GROUP_ROWS, MAX_GROUP_ROWS};
use platodb_store::{BTree, Cursor, MemVfs, Options, Pager};
use std::path::Path;

struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }

    fn below(&mut self, n: u64) -> u64 {
        self.next() % n
    }
}

fn pairs(t: &BTree) -> Vec<(Vec<u8>, Vec<u8>)> {
    let mut c = Cursor::new(t);
    c.first().unwrap();
    let mut out = Vec::new();
    while c.valid() {
        out.push((c.key().to_vec(), c.value().unwrap()));
        c.next().unwrap();
    }
    out
}

/// A row of a `posts`-like table: an author, a time, one of a few
/// words (sometimes NULL).
fn value(r: &mut Rng) -> Vec<u8> {
    let words = ["today new", "trip photo", "match notes", "recipe"];
    let text = match r.below(10) {
        0 => Value::Null,
        _ => Value::Text(words[r.below(4) as usize].into()),
    };
    row::encode(&[
        Value::Int(r.below(400) as i64),
        Value::Timestamp(
            1_796_000_000_000_000 + r.below(500) as i64 * 3_600_000_000,
        ),
        text,
    ])
}

/// The i-th key of a phase, and whether to delete it.
type Phase = dyn Fn(&mut Rng, u64) -> (i64, bool);

#[test]
fn a_copy_keeps_the_rows_of_its_keyspace() {
    let vfs = MemVfs::new();
    let mut p =
        Pager::create(&vfs, Path::new("c.db"), Options::default()).unwrap();
    let mut r = Rng(19);
    // 3,000 rows, keys 0, 10, 20, ...: three groups, built in one pass.
    p.begin_write().unwrap();
    let (tr, tc) = {
        let rows = BTree::create(&p).unwrap();
        for i in 0..3000 {
            rows.put(&key::encode(&[Value::Int(i * 10)]), &value(&mut r))
                .unwrap();
        }
        let copy = BTree::create(&p).unwrap();
        let b = columns::build(&rows, &copy).unwrap();
        assert_eq!((b.rows, b.groups), (3000, 3));
        assert_eq!(columns::rows(&copy).unwrap(), pairs(&rows));
        (rows.root(), copy.root())
    };
    p.commit().unwrap();
    let mut biggest = 0;
    // Then: rows put into the first group's middle until it splits; new
    // rows before the first and after the last; deletes, some of a
    // group's first row, and replaced rows.
    let phases: [&Phase; 3] = [
        &|_, i| match i {
            0..1024 => (i as i64 * 10 + 5, false),
            _ => ((i - 1024) as i64 * 10 + 7, false),
        },
        &|r, _| (r.below(32_000) as i64 - 1000, false),
        &|r, _| (r.below(3200) as i64 * 10, r.below(4) > 0),
    ];
    for (n, phase) in phases.iter().enumerate() {
        p.begin_write().unwrap();
        {
            let rows = BTree::open(&p, tr);
            let copy = BTree::open(&p, tc);
            for i in 0..[1026, 150, 400][n] {
                let (k, del) = phase(&mut r, i);
                let k = key::encode(&[Value::Int(k)]);
                if del {
                    let a = rows.delete(&k).unwrap();
                    let b = columns::delete_row(&copy, &k).unwrap();
                    assert_eq!(a, b);
                } else {
                    let v = value(&mut r);
                    rows.put(&k, &v).unwrap();
                    columns::put_row(&copy, &k, &v).unwrap();
                }
            }
            assert_eq!(
                columns::rows(&copy).unwrap(),
                pairs(&rows),
                "phase {n}"
            );
            let hs = columns::headers(&copy).unwrap();
            if n == 0 {
                // 1,024 + 1,026 rows in the first group: split in two.
                let sizes: Vec<usize> = hs.iter().map(|h| h.rows).collect();
                assert_eq!(sizes, [1025, 1025, 1024, 952]);
            }
            for h in hs {
                assert!(h.rows <= MAX_GROUP_ROWS);
                biggest = biggest.max(h.rows);
            }
        }
        p.commit().unwrap();
    }
    assert!(biggest > GROUP_ROWS, "no group grew past {GROUP_ROWS}");
    p.begin_write().unwrap();
    let copy = BTree::open(&p, tc);
    let groups = columns::headers(&copy).unwrap().len();
    println!("{groups} groups, the largest had {biggest} rows");
}

#[test]
fn a_copy_refuses_rows_of_another_shape() {
    let vfs = MemVfs::new();
    let p = Pager::create(&vfs, Path::new("c.db"), Options::default()).unwrap();
    p.begin_write().unwrap();
    let copy = BTree::create(&p).unwrap();
    let k = key::encode(&[Value::Int(1)]);
    columns::put_row(&copy, &k, &row::encode(&[Value::Int(1)])).unwrap();
    let k2 = key::encode(&[Value::Int(2)]);
    let e = columns::put_row(&copy, &k2, &row::encode(&[])).unwrap_err();
    assert_eq!(e.sqlstate(), Some("42809"), "{e}");
}
