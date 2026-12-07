//! The host interface (spec 13.2): the only way a program learns anything
//! that is not in its code, its arguments or its snapshot of the database.
//! A run asks the host at most once for the time and once for a seed, so
//! a run is replayed exactly by handing it the same two numbers. Chapter
//! 11 adds a third answer, the run's fuel: how many instructions it may
//! execute (spec 13.2.3). Chapter 14 adds two for the sorter: how much
//! memory a sorter may hold before it spills (13.2.4), and scratch files
//! to spill to (13.2.5).

use platodb_store::{MemVfs, Vfs, VfsFile};
use std::io;
use std::path::Path;

/// The sort memory of a host that does not choose: 4 MiB, PostgreSQL's
/// default `work_mem`.
pub const SORT_MEMORY: u64 = 4 << 20;

/// What the world outside the machine supplies.
pub trait Host {
    /// The time of the run: microseconds since 1970-01-01T00:00:00Z.
    fn now(&mut self) -> i64;
    /// The seed of the run's random numbers (spec 13.2.2).
    fn seed(&mut self) -> u64;
    /// The most instructions the run may execute (spec 13.2.3), asked
    /// once, before the first.
    fn fuel(&mut self) -> u64;
    /// The most bytes one sorter keeps in memory before it writes a
    /// sorted run to a scratch file (spec 13.2.4). Asked once per
    /// sorter, when it opens.
    fn sort_memory(&mut self) -> u64 {
        SORT_MEMORY
    }
    /// A new, empty file that lives as long as the handle: where a
    /// sorter spills (spec 13.2.5). By default, memory.
    fn scratch(&mut self) -> io::Result<Box<dyn VfsFile>> {
        MemVfs::new().open(Path::new("scratch"), true)
    }
}

/// A host that always answers the same: for tests, for the conformance
/// suite, and for replaying a run whose time and seed were recorded.
#[derive(Clone, Copy, Debug)]
pub struct Fixed {
    pub now: i64,
    pub seed: u64,
    pub fuel: u64,
}

impl Host for Fixed {
    fn now(&mut self) -> i64 {
        self.now
    }

    fn seed(&mut self) -> u64 {
        self.seed
    }

    fn fuel(&mut self) -> u64 {
        self.fuel
    }
}

/// SplitMix64 (spec 13.2.2): every build draws the same numbers from the
/// same seed, because the generator is these few lines of integer
/// arithmetic, not a platform's.
pub fn splitmix64(state: &mut u64) -> u64 {
    *state = state.wrapping_add(0x9e37_79b9_7f4a_7c15);
    let mut z = *state;
    z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    z ^ (z >> 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn splitmix64_reference_values() {
        // The first outputs for seed 0, as in the reference C code by
        // Sebastiano Vigna (prng.di.unimi.it/splitmix64.c).
        let mut s = 0;
        assert_eq!(splitmix64(&mut s), 0xe220_a839_7b1d_cdaf);
        assert_eq!(splitmix64(&mut s), 0x6e78_9e6a_a1b9_65f4);
    }
}
