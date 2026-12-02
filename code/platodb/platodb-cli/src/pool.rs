//! `platodb debug grow|pages|cache|memory`: the pager and the buffer pool
//! of chapter 4 at work. Every number printed is a count, not a time, so
//! it is the same on every machine.

use crate::inspect::{open, options};
use platodb_format::PAGE_SIZE;
use platodb_format::page::{PageHeader, PageType};
use platodb_store::pool::frame_overhead;
use platodb_store::{MemVfs, Options, OsVfs, Pager, Policy};
use std::path::Path;

fn num<T: std::str::FromStr>(s: &str) -> Result<T, String> {
    s.parse().map_err(|_| format!("bad number '{s}'"))
}

/// `debug grow FILE N`: appends N empty leaf pages.
pub fn grow(args: &[String]) -> Result<(), String> {
    let (path, n, frames) = match args {
        [p, n] => (p, n, None),
        [p, n, f] if f.starts_with("frames=") => (p, n, Some(&f[7..])),
        _ => return Err("usage: platodb debug grow FILE N [frames=F]".into()),
    };
    let n: u32 = num(n)?;
    let mut opts = options();
    if let Some(f) = frames {
        opts.frames = num(f)?;
    }
    let mut pager = Pager::open(&OsVfs, Path::new(path), opts)
        .map_err(|e| format!("{path}: {e}"))?;
    for _ in 0..n {
        pager.allocate(PageType::Leaf).map_err(|e| e.to_string())?;
    }
    let written = pager.commit().map_err(|e| e.to_string())?;
    let s = pager.stats();
    println!(
        "{path}: {n} pages added, {} in all; {written} written at commit, \
         {} by eviction",
        pager.page_count(),
        s.writes - written as u64
    );
    pager.close().map_err(|e| e.to_string())
}

/// `debug pages FILE [FIRST [COUNT]]`: each page's header, read through
/// the pager (which checks every page's CRC32C on the way in).
pub fn pages(args: &[String]) -> Result<(), String> {
    let Some(path) = args.first() else {
        return Err("usage: platodb debug pages FILE [FIRST [COUNT]]".into());
    };
    let pager = open(path)?;
    let first: u32 = args.get(1).map_or(Ok(1), |s| num(s))?;
    let count: u32 = args.get(2).map_or(Ok(u32::MAX), |s| num(s))?;
    let end = pager.page_count().min(first.saturating_add(count));
    println!("page  type        cells  content  holes  link");
    for pgno in first.max(1)..end {
        let page = pager.get(pgno).map_err(|e| e.to_string())?;
        let h = PageHeader::read(&page[..], pgno).map_err(|e| e.to_string())?;
        println!(
            "{pgno:>4}  {:<10} {:>6} {:>8} {:>6} {:>5}",
            h.ty.name(),
            h.cells,
            h.content,
            h.holes,
            h.link
        );
    }
    print_stats(&pager);
    Ok(())
}

fn print_stats(pager: &Pager) {
    let s = pager.stats();
    let pool = pager.pool();
    println!(
        "pool: {} frames ({}), {} hits, {} misses, {} reads, {} writes, \
         {} evictions",
        pool.frames(),
        pool.policy().name(),
        s.hits,
        s.misses,
        s.reads,
        s.writes,
        s.evictions
    );
}

/// A Zipf distribution over `n` ranks: rank 0 is the most popular, and
/// rank k is asked for in proportion to 1 / (k+1). The exponent is fixed
/// at 1 because `powf` comes from each platform's math library, which
/// may round differently; division is IEEE 754 everywhere, so the
/// workload, and every count it produces, is the same on every OS.
struct Zipf {
    cdf: Vec<f64>,
}

impl Zipf {
    fn new(n: usize) -> Zipf {
        let mut cdf = Vec::with_capacity(n);
        let mut sum = 0.0;
        for k in 0..n {
            sum += 1.0 / (k + 1) as f64;
            cdf.push(sum);
        }
        for c in &mut cdf {
            *c /= sum;
        }
        Zipf { cdf }
    }

    fn sample(&self, rng: &mut u64) -> usize {
        let u = (splitmix(rng) >> 11) as f64 / (1u64 << 53) as f64;
        self.cdf.partition_point(|&c| c < u).min(self.cdf.len() - 1)
    }
}

/// SplitMix64: a fixed seed gives the same workload on every machine.
fn splitmix(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

fn gcd(a: usize, b: usize) -> usize {
    if b == 0 { a } else { gcd(b, a % b) }
}

struct Run {
    frames: usize,
    lookups: u64,
    scans: u64,
    seed: u64,
    /// Scans read with `get_once` instead of `get`.
    once: bool,
}

/// One policy over one workload: `lookups` Zipf-distributed page reads,
/// and (if `scans` > 0) that many full scans of the file spread evenly
/// among them. Returns (lookup hits, lookup misses, file reads).
fn run_policy(path: &str, policy: Policy, r: &Run) -> Result<[u64; 3], String> {
    let opts = Options {
        frames: r.frames,
        policy,
        ..options()
    };
    let pager = Pager::open(&OsVfs, Path::new(path), opts)
        .map_err(|e| format!("{path}: {e}"))?;
    let pages = (pager.page_count() - 1) as usize;
    let zipf = Zipf::new(pages);
    // Spread the hot ranks over the file instead of pages 1, 2, 3...
    let mut step = 7919 % pages.max(2);
    while gcd(step, pages) != 1 {
        step += 1;
    }
    let mut rng = r.seed;
    let every = r.lookups / (r.scans + 1);
    let (mut hits, mut misses) = (0, 0);
    for i in 1..=r.lookups {
        let pgno = 1 + (zipf.sample(&mut rng) * step % pages) as u32;
        let before = pager.stats().hits;
        drop(pager.get(pgno).map_err(|e| e.to_string())?);
        if pager.stats().hits > before {
            hits += 1;
        } else {
            misses += 1;
        }
        if r.scans > 0 && i % every == 0 && i / every <= r.scans {
            for pgno in 1..=pages as u32 {
                let page = if r.once {
                    pager.get_once(pgno)
                } else {
                    pager.get(pgno)
                };
                drop(page.map_err(|e| e.to_string())?);
            }
        }
    }
    Ok([hits, misses, pager.stats().reads])
}

/// `debug cache FILE [frames=N] [lookups=N] [scans=N] [seed=N]
/// [once=yes] [policy=lru|clock|2q]`: the same workload under each policy.
pub fn cache(args: &[String]) -> Result<(), String> {
    let Some(path) = args.first() else {
        return Err("usage: platodb debug cache FILE [key=value...]".into());
    };
    let mut r = Run {
        frames: 500,
        lookups: 1_000_000,
        scans: 0,
        seed: 1,
        once: false,
    };
    let mut policies = vec![Policy::Lru, Policy::Clock, Policy::TwoQ];
    for a in &args[1..] {
        let Some((k, v)) = a.split_once('=') else {
            return Err(format!("expected key=value, got '{a}'"));
        };
        match k {
            "frames" => r.frames = num(v)?,
            "lookups" => r.lookups = num(v)?,
            "scans" => r.scans = num(v)?,
            "seed" => r.seed = num(v)?,
            "once" => r.once = v == "yes",
            "policy" => {
                policies = vec![Policy::parse(v).ok_or("unknown policy")?]
            }
            _ => return Err(format!("unknown setting '{k}'")),
        }
    }
    let pages = open(path)?.page_count() - 1;
    println!(
        "{pages} pages, {} frames ({} KiB), zipf, {} lookups, \
         {} scans{}, seed {}",
        r.frames,
        r.frames * PAGE_SIZE / 1024,
        r.lookups,
        r.scans,
        if r.once { " read once" } else { "" },
        r.seed
    );
    println!("policy  lookup hits  lookup misses  hit rate  file reads");
    for p in policies {
        let [hits, misses, reads] = run_policy(path, p, &r)?;
        let rate = 100.0 * hits as f64 / (hits + misses) as f64;
        println!(
            "{:<7} {hits:>11} {misses:>14} {rate:>8.2}% {reads:>11}",
            p.name()
        );
    }
    Ok(())
}

/// Pages of WebAssembly linear memory (64 KiB each), on a wasm build.
#[cfg(target_arch = "wasm32")]
fn linear_pages() -> Option<usize> {
    Some(core::arch::wasm32::memory_size::<0>())
}

#[cfg(not(target_arch = "wasm32"))]
fn linear_pages() -> Option<usize> {
    None
}

fn show_memory(when: &str) {
    match linear_pages() {
        Some(p) => println!("{when:<28} {p:>6} pages ({} KiB)", p * 64),
        None => println!("{when:<28} (not a WebAssembly build)"),
    }
}

/// `debug memory FRAMES`: what a pool of FRAMES frames costs, and what
/// happens to WebAssembly linear memory when the pool is dropped.
pub fn memory(args: &[String]) -> Result<(), String> {
    let [frames] = args else {
        return Err("usage: platodb debug memory FRAMES".to_string());
    };
    let frames: usize = num(frames)?;
    let per = PAGE_SIZE + frame_overhead();
    println!(
        "{frames} frames: {} KiB of pages + {} bytes of bookkeeping each",
        frames * PAGE_SIZE / 1024,
        frame_overhead()
    );
    println!("pool memory, at least         {} KiB", frames * per / 1024);
    show_memory("linear memory at start");
    let vfs = MemVfs::new();
    let opts = Options {
        frames,
        ..Options::default()
    };
    let pager = Pager::create(&vfs, Path::new("m.db"), opts)
        .map_err(|e| e.to_string())?;
    show_memory("with the pool");
    drop(pager);
    show_memory("after dropping it");
    let again = Pager::create(&vfs, Path::new("n.db"), opts)
        .map_err(|e| e.to_string())?;
    show_memory("with a second pool");
    drop(again);
    Ok(())
}
