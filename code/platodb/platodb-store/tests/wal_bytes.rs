//! The bytes of a WAL after one commit, pinned by a conformance vector
//! (spec 4.8): a new database, one put, one commit, no checkpoint. From
//! chapter 8 on, zeros written ahead follow the two frames.
use platodb_format::wal::{FRAME_LEN, WAL_HEADER_LEN};
use platodb_format::{Value, key, row};
use platodb_store::wal::WAL_GROW;
use platodb_store::{BTree, MemVfs, Options, Pager, Vfs, wal_path};
use std::path::Path;

fn hex_lines(at: usize, b: &[u8]) -> String {
    b.chunks(16)
        .enumerate()
        .map(|(i, c)| {
            let h: Vec<String> = c.iter().map(|x| format!("{x:02x}")).collect();
            format!("{:>6}  {}\n", at + 16 * i, h.join(" "))
        })
        .collect()
}

#[test]
fn wal_bytes_match_the_conformance_vector() {
    let vfs = MemVfs::new();
    let path = Path::new("w.db");
    let mut pager = Pager::create(&vfs, path, Options::default()).unwrap();
    let tree = BTree::create(&pager).unwrap();
    pager.update_header(|h| h.kv_root = tree.root());
    let k = key::encode(&[Value::Int(1)]);
    tree.put(&k, &row::encode(&[Value::Int(10)])).unwrap();
    pager.commit().unwrap();
    let f = vfs.open(&wal_path(path), false).unwrap();
    let mut wal = vec![0u8; f.size().unwrap() as usize];
    f.read_at(&mut wal, 0).unwrap();
    assert_eq!(wal.len(), WAL_HEADER_LEN + WAL_GROW as usize * FRAME_LEN);
    let ahead = &wal[WAL_HEADER_LEN + 2 * FRAME_LEN..];
    assert!(ahead.iter().all(|&b| b == 0), "zeros after the frames");
    let mut got = hex_lines(0, &wal[..32]);
    for n in 0..2 {
        let at = WAL_HEADER_LEN + n * FRAME_LEN;
        got += &hex_lines(at, &wal[at..at + 24]);
    }
    let vector = include_str!("../../conformance/store/wal.txt");
    let want: String = vector
        .lines()
        .filter(|l| !l.starts_with('#'))
        .map(|l| format!("{l}\n"))
        .collect();
    assert_eq!(got, want, "got:\n{got}");
}
