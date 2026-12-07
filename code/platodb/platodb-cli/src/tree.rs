//! `platodb debug load|delete|sessions|tree|check`: the B+tree of chapter
//! 5 at work on the social app's `sessions` (token -> user, expiry).
//! Every number printed is a count, so it is the same on every machine.

use crate::inspect::options;
use crate::kv::{self, show_key};
use platodb_format::{PAGE_SIZE, Value, key, row};
use platodb_store::check::{Report, check};
use platodb_store::node::Node;
use platodb_store::{OsVfs, Pager, Tuning};
use std::path::Path;

fn num<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad number '{s}'"))
}

/// SplitMix64, as in chapters 3 and 4: a seed gives the same sessions on
/// every machine.
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

/// One row of `sessions`: a 22-character token (132 random bits in the
/// URL-safe base64 alphabet), a user id and an expiry.
pub struct Session {
    pub token: String,
    pub user: i64,
    pub expires: i64,
}

/// 2026-12-02T00:00:00Z in microseconds.
const BASE_US: i64 = 1_796_169_600_000_000;
const ALPHABET: &[u8; 64] =
    b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";

pub fn sessions(n: u64, seed: u64, sorted: bool) -> Vec<Session> {
    let mut r = seed;
    let mut all: Vec<Session> = (0..n)
        .map(|_| {
            let (a, b, c) =
                (splitmix(&mut r), splitmix(&mut r), splitmix(&mut r));
            let bits = [a, b, c];
            let token = (0..22)
                .map(|i| {
                    let six = (bits[i / 10] >> (6 * (i % 10))) & 63;
                    ALPHABET[six as usize] as char
                })
                .collect();
            let month = 30 * 86_400 * 1_000_000;
            Session {
                token,
                user: 1 + (splitmix(&mut r) % 1_000_000) as i64,
                expires: BASE_US + (splitmix(&mut r) % month) as i64,
            }
        })
        .collect();
    if sorted {
        all.sort_by(|x, y| x.token.cmp(&y.token));
    }
    all
}

pub fn session_key(s: &Session) -> Vec<u8> {
    key::encode(&[Value::Text(s.token.clone())])
}

pub fn session_value(s: &Session) -> Vec<u8> {
    row::encode(&[Value::Int(s.user), Value::Timestamp(s.expires)])
}

struct LoadArgs {
    seed: u64,
    sorted: bool,
    frames: usize,
    tuning: Tuning,
}

fn load_args(args: &[String]) -> Result<LoadArgs, String> {
    let mut a = LoadArgs {
        seed: 1,
        sorted: false,
        frames: options().frames,
        tuning: Tuning::default(),
    };
    for s in args {
        match s.split_once('=') {
            Some(("seed", v)) => a.seed = num(v)?,
            Some(("order", "sorted")) => a.sorted = true,
            Some(("order", "random")) => a.sorted = false,
            Some(("frames", v)) => a.frames = num(v)?,
            Some(("split", "half")) => a.tuning.append_split = false,
            Some(("truncate", "no")) => a.tuning.suffix_truncation = false,
            _ => return Err(format!("unknown setting '{s}'")),
        }
    }
    Ok(a)
}

/// `debug load FILE N [seed=S] [order=sorted] [frames=F] [split=half]
/// [truncate=no]`: puts N sessions into the file's tree.
pub fn load(args: &[String]) -> Result<(), String> {
    let [path, n, rest @ ..] = args else {
        return Err("usage: platodb debug load FILE N [key=value...]".into());
    };
    let n: u64 = num(n)?;
    let a = load_args(rest)?;
    let opts = platodb_store::Options {
        frames: a.frames,
        ..options()
    };
    let mut pager = Pager::open(&OsVfs, Path::new(path), opts)
        .map_err(|e| format!("{path}: {e}"))?;
    let e = |e: platodb_store::StoreError| e.to_string();
    {
        let tree = kv::tree(&pager, true)?.with_tuning(a.tuning);
        for s in sessions(n, a.seed, a.sorted) {
            tree.put(&session_key(&s), &session_value(&s)).map_err(e)?;
        }
    }
    let flushed = pager.commit().map_err(e)?;
    let s = pager.stats();
    let w = pager.wal_stats();
    println!(
        "{n} sessions put ({} order, seed {}): file has {} pages",
        if a.sorted { "sorted" } else { "random" },
        a.seed,
        pager.page_count()
    );
    println!(
        "pool of {} frames: {} reads, {} writes ({} by eviction)",
        pager.pool().frames(),
        s.reads,
        s.writes,
        s.writes - flushed as u64
    );
    println!(
        "wal: {} frames written, {} pages written again in place, {} \
         commit, {} syncs",
        w.frames, w.overwritten, w.commits, w.syncs
    );
    pager.close().map_err(e)?;
    Ok(())
}

/// The sessions `debug delete` removes: about `pct` percent of the N
/// sessions of `seed`, chosen by a second random stream.
fn doomed(n: u64, seed: u64, pct: u64) -> Vec<Session> {
    let mut r = seed ^ 0xde1e7e;
    let mut all = sessions(n, seed, false);
    all.retain(|_| splitmix(&mut r) % 100 < pct);
    all
}

/// `debug delete FILE N PERCENT [seed=S]`: makes the same N sessions
/// again and deletes about PERCENT of them, chosen at random.
pub fn delete(args: &[String]) -> Result<(), String> {
    let [path, n, pct, rest @ ..] = args else {
        return Err(
            "usage: platodb debug delete FILE N PERCENT [seed=S]".into()
        );
    };
    let a = load_args(rest)?;
    let mut pager = kv::open(path)?;
    let e = |e: platodb_store::StoreError| e.to_string();
    let mut gone = 0;
    {
        let tree = kv::tree(&pager, false)?;
        for s in doomed(num(n)?, a.seed, num(pct)?) {
            gone += tree.delete(&session_key(&s)).map_err(e)? as u64;
        }
    }
    pager.commit().map_err(e)?;
    let pages = pager.page_count();
    pager.close().map_err(e)?;
    println!("{gone} sessions deleted; file has {pages} pages");
    Ok(())
}

/// `debug sessions N [seed=S] [order=sorted] [delete=PERCENT]`: the same
/// rows as SQL, for loading the same keys into SQLite; with `delete`, the
/// DELETE statements for what `debug delete` removes.
pub fn sql(args: &[String]) -> Result<(), String> {
    let [n, rest @ ..] = args else {
        return Err("usage: platodb debug sessions N [seed=S]".into());
    };
    let (mut opts, mut delete) = (Vec::new(), None);
    for a in rest {
        match a.strip_prefix("delete=") {
            Some(p) => delete = Some(num::<u64>(p)?),
            None => opts.push(a.clone()),
        }
    }
    let a = load_args(&opts)?;
    let n = num(n)?;
    let mut out = String::from("BEGIN;\n");
    match delete {
        None => {
            for s in sessions(n, a.seed, a.sorted) {
                out.push_str(&format!(
                    "INSERT INTO sessions VALUES('{}',{},{});\n",
                    s.token, s.user, s.expires
                ));
            }
        }
        Some(pct) => {
            for s in doomed(n, a.seed, pct) {
                let t = s.token;
                out.push_str(&format!(
                    "DELETE FROM sessions WHERE token='{t}';\n"
                ));
            }
        }
    }
    out.push_str("COMMIT;");
    println!("{out}");
    Ok(())
}

/// `debug blob FILE KEY BYTES`: stores a row holding one bytes value
/// of BYTES bytes under KEY, to see overflow pages.
pub fn blob(args: &[String]) -> Result<(), String> {
    let [path, k, n] = args else {
        return Err("usage: platodb debug blob FILE KEY BYTES".into());
    };
    let n: usize = num(n)?;
    let (v, d) = platodb_format::literal::parse_key_part(k)?;
    let value = row::encode(&[Value::Bytes((0..n).map(|i| i as u8).collect())]);
    let mut pager = kv::open(path)?;
    let e = |e: platodb_store::StoreError| e.to_string();
    kv::tree(&pager, true)?
        .put(&key::encode_dir(&[(v, d)]), &value)
        .map_err(e)?;
    pager.commit().map_err(e)?;
    let pages = pager.page_count();
    pager.close().map_err(e)?;
    println!(
        "stored a value of {} bytes; file has {pages} pages",
        value.len()
    );
    Ok(())
}

/// `debug tree FILE [show=LEVELS]`: the tree's shape, level by level,
/// and the first LEVELS levels page by page.
pub fn tree(args: &[String]) -> Result<(), String> {
    let [path, rest @ ..] = args else {
        return Err("usage: platodb debug tree FILE [show=LEVELS]".into());
    };
    let mut show = 0;
    for s in rest {
        match s.split_once('=') {
            Some(("show", v)) => show = num(v)?,
            _ => return Err(format!("unknown setting '{s}'")),
        }
    }
    let pager = kv::open(path)?;
    let root = kv::tree(&pager, false)?.root();
    let r = check(&pager, &[root]);
    if show > 0 {
        outline(&pager, root, 0, show)?;
    }
    summary(&pager, root, &r);
    for p in &r.problems {
        println!("problem: {p}");
    }
    Ok(())
}

fn summary(pager: &Pager, root: u32, r: &Report) {
    println!(
        "tree at page {root}: height {}, {} keys",
        r.levels.len(),
        r.keys()
    );
    println!("level  type       pages      cells   fill  key bytes/cell");
    let height = r.levels.len();
    for (i, l) in r.levels.iter().enumerate() {
        let bytes = l.pages * PAGE_SIZE as u64;
        let fill = 100.0 * (bytes - l.unused) as f64 / bytes as f64;
        let per = l.key_bytes as f64 / l.cells.max(1) as f64;
        println!(
            "{i:>5}  {:<8} {:>7} {:>10} {fill:>5.1}% {per:>15.1}",
            if i + 1 == height { "leaf" } else { "interior" },
            l.pages,
            l.cells
        );
    }
    println!(
        "overflow pages {}, free pages {}, file pages {}",
        r.overflow_pages,
        r.free_pages,
        pager.page_count()
    );
}

/// Pages of the top `levels` levels, children indented, with the first
/// key of each leaf and the separators between children.
fn outline(
    pager: &Pager,
    pgno: u32,
    depth: usize,
    levels: usize,
) -> Result<(), String> {
    let e = |e: platodb_store::StoreError| e.to_string();
    let pad = "  ".repeat(depth);
    let (leaf, cells, seps, children, first) = {
        let page = pager.get(pgno).map_err(e)?;
        let n = Node::read(&page[..], pgno).map_err(e)?;
        let seps: Vec<Vec<u8>> = (0..n.cells())
            .map(|i| n.key(i).map(<[u8]>::to_vec))
            .collect::<Result<_, _>>()
            .map_err(e)?;
        let children: Vec<u32> = if n.is_leaf() {
            vec![]
        } else {
            (0..=n.cells())
                .map(|i| n.child(i))
                .collect::<Result<_, _>>()
                .map_err(e)?
        };
        let first = seps.first().map(|k| show_key(k)).unwrap_or_default();
        (n.is_leaf(), n.cells(), seps, children, first)
    };
    if leaf {
        // The separators around it show where the leaf's range ends.
        println!("{pad}page {pgno} leaf, {cells} keys from {first}");
        return Ok(());
    }
    println!("{pad}page {pgno} interior, {} children", children.len());
    if depth + 1 >= levels {
        return Ok(());
    }
    for (i, child) in children.iter().enumerate() {
        if i > 0 {
            println!("{pad}  > {}", show_key(&seps[i - 1]));
        }
        outline(pager, *child, depth + 1, levels)?;
    }
    Ok(())
}

/// `platodb check FILE` (and `debug check`): what recovery found in the
/// WAL, then spec 4.4 to 4.6 on every page, read through the WAL.
pub fn check_file(args: &[String]) -> Result<(), String> {
    let [path] = args else {
        return Err("usage: platodb check FILE".into());
    };
    let pager = kv::open(path)?;
    println!("{path}: wal {}", crate::inspect::wal_line(&pager));
    // The catalog (stored programs, chapter 11), the key-value tree, and
    // every keyspace the catalog names (chapter 12).
    let roots =
        platodb_store::catalog::roots(&pager).map_err(|e| e.to_string())?;
    let r = check(&pager, &roots);
    if r.problems.is_empty() {
        // Chapter 14: every index holds exactly the entries its table's
        // rows call for, checked through the library.
        pager.close().map_err(|e| e.to_string())?;
        let db = platodb::Database::open_with(
            &platodb_store::OsVfs,
            std::path::Path::new(path),
            crate::inspect::options(),
            Box::new(crate::vm::System::from_env()?),
        )
        .map_err(|e| format!("{path}: {e}"))?;
        let lines = db.check_indexes().map_err(|e| e.to_string());
        db.close().map_err(|e| e.to_string())?;
        let lines = lines?;
        let bad = lines.iter().filter(|l| !l.1).count();
        for (l, _) in &lines {
            println!("{path}: {l}");
        }
        if bad > 0 {
            let what = if bad == 1 { "index" } else { "indexes" };
            return Err(format!("{path}: {bad} {what} wrong"));
        }
        let tree: u64 = r.levels.iter().map(|l| l.pages).sum();
        println!(
            "{path}: ok, {}, height {}; pages: {tree} tree, {} overflow, \
             {} free",
            kv::count(r.keys(), "key"),
            r.levels.len(),
            r.overflow_pages,
            r.free_pages
        );
        return Ok(());
    }
    for p in r.problems.iter().take(20) {
        println!("{path}: {p}");
    }
    Err(format!("{path}: {} problems", r.problems.len()))
}
