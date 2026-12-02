//! A damaged tree page must give an error, never a panic (WRITERS: never
//! panic on input). The checksum would catch random damage on its way in,
//! so this test damages pages and then re-seals them: the pager accepts
//! them, and the B+tree code meets bytes no writer would produce.
use platodb_format::{PAGE_SIZE, page};
use platodb_store::check::check;
use platodb_store::{BTree, Cursor, MemVfs, Options, Pager, Vfs};
use std::path::Path;

fn rng(s: &mut u64) -> u64 {
    *s = s.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *s;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[test]
fn damaged_pages_give_errors_not_panics() {
    let vfs = MemVfs::new();
    let path = Path::new("d.db");
    let root = {
        let mut pager = Pager::create(&vfs, path, Options::default()).unwrap();
        let tree = BTree::create(&pager).unwrap();
        for i in 0..3_000u32 {
            let v = vec![i as u8; if i % 97 == 0 { 9_000 } else { 20 }];
            tree.put(format!("key{i:05}").as_bytes(), &v).unwrap();
        }
        for i in (0..3_000u32).step_by(3) {
            tree.delete(format!("key{i:05}").as_bytes()).unwrap();
        }
        let root = tree.root();
        pager.commit().unwrap();
        pager.close().unwrap();
        root
    };
    let file = vfs.open(path, false).unwrap();
    let pages = (file.size().unwrap() / PAGE_SIZE as u64) as u32;
    let mut s = 1u64;
    let (mut errors, mut runs) = (0, 0);
    for _ in 0..400 {
        let pgno = 1 + (rng(&mut s) % (pages as u64 - 1)) as u32;
        let off = pgno as u64 * PAGE_SIZE as u64;
        let mut good = vec![0u8; PAGE_SIZE];
        file.read_at(&mut good, off).unwrap();
        let mut bad = good.clone();
        // A few bytes anywhere, or one in the header and slots.
        for _ in 0..1 + rng(&mut s) % 4 {
            let at = if rng(&mut s).is_multiple_of(2) {
                4 + rng(&mut s) as usize % 60
            } else {
                4 + rng(&mut s) as usize % (PAGE_SIZE - 4)
            };
            bad[at] = rng(&mut s) as u8;
        }
        page::seal(&mut bad, pgno);
        file.write_at(&bad, off).unwrap();
        {
            let pager = Pager::open(&vfs, path, Options::default()).unwrap();
            let tree = BTree::open(&pager, root);
            let mut failed = !check(&pager, &[root]).problems.is_empty();
            let mut c = Cursor::new(&tree);
            let mut walk = c.first();
            while walk.is_ok() && c.valid() {
                walk = c.value().and_then(|_| c.next());
            }
            failed |= walk.is_err();
            for i in (0..3_000u32).step_by(29) {
                let k = format!("key{i:05}");
                failed |= tree.get(k.as_bytes()).is_err();
                failed |= tree.put(k.as_bytes(), &[1; 30]).is_err();
                failed |=
                    tree.delete(format!("key{:05}", i + 1).as_bytes()).is_err();
            }
            errors += failed as u32;
            runs += 1;
        }
        file.write_at(&good, off).unwrap();
    }
    println!("{runs} damaged files, {errors} with an error found");
    // Many changes land in values or free space and harm nothing.
    assert!(errors > runs / 4);
}
