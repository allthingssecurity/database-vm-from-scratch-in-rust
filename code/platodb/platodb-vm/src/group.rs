//! The group table (spec 2.3.5; chapter 23): hash aggregation. A query
//! that groups its rows (`GROUP BY`) keeps, for each group, the values
//! of a few registers: the group's own values and its running sums,
//! counts, minimums and maximums. Chapter 14 found the groups by sorting
//! every row by its group key. A group table finds a row's group in a
//! hash table instead, in one step, however many rows there are.
//!
//! The registers a group keeps are named in the cursor's declaration
//! (`.group c2 r4 r5 r6`). Those registers always hold the values of the
//! **current** group. `group c, k, @old` makes the group with key `k`
//! current: it saves the registers into the group that was current,
//! and loads those of group `k` if it exists (and jumps to `@old`) or
//! makes a new group and leaves the registers for the program to set.
//! `first` and `next` then walk the groups in key order, loading each
//! one's registers in turn, so the output does not depend on the order
//! of a hash table, which no build may let reach a result (spec 11.10).
//!
//! Rows in arrival order: a group's sums add its rows in the order they
//! came, as the sorter's stable sort did, so a float sum has the same
//! bits either way.

use crate::eval::{Fault, fault};
use platodb_format::Value;
use std::collections::HashMap;

/// What a group table did, for `Stats`.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct GroupStats {
    /// `group` instructions: rows put into a group.
    pub rows: u64,
    /// Of those, the ones that looked in the hash table: the row's key
    /// was not the current group's.
    pub probes: u64,
    /// Groups made.
    pub groups: u64,
}

pub struct Groups {
    /// The registers each group keeps (from the declaration).
    pub run: Vec<usize>,
    /// Key to the group's number: only looked up, never walked.
    index: HashMap<Vec<u8>, usize>,
    keys: Vec<Vec<u8>>,
    saved: Vec<Vec<Value>>,
    current: Option<usize>,
    /// The groups in key order, and where `next` stands in it: set by
    /// `first`.
    order: Vec<usize>,
    at: usize,
    /// `first` ran: no more rows.
    read: bool,
    pub stats: GroupStats,
}

impl Groups {
    pub fn new(run: Vec<usize>) -> Groups {
        Groups {
            run,
            index: HashMap::new(),
            keys: Vec::new(),
            saved: Vec::new(),
            current: None,
            order: Vec::new(),
            at: 0,
            read: false,
            stats: GroupStats::default(),
        }
    }

    /// `group`: makes the group of key `k` current. True if it existed
    /// (its registers are loaded), false if it is new (the registers
    /// still hold the last group's values, for the program to reset).
    /// 55000 once `first` has read the table, as for a sorter.
    pub fn group(
        &mut self,
        k: &[u8],
        regs: &mut [Value],
    ) -> Result<bool, Fault> {
        if self.read {
            return Err(fault(
                "55000",
                "a group table takes no rows once it has been read",
            ));
        }
        self.stats.rows += 1;
        // Rows of one group often come together: no lookup then.
        if let Some(g) = self.current
            && self.keys[g] == k
        {
            return Ok(true);
        }
        self.stats.probes += 1;
        self.save(regs);
        match self.index.get(k) {
            Some(&g) => {
                self.load(g, regs);
                Ok(true)
            }
            None => {
                let g = self.keys.len();
                self.index.insert(k.to_vec(), g);
                self.keys.push(k.to_vec());
                self.saved.push(Vec::new());
                self.current = Some(g);
                self.stats.groups += 1;
                Ok(false)
            }
        }
    }

    /// `first`: the groups in key order; loads the smallest. False if
    /// there are none.
    pub fn first(&mut self, regs: &mut [Value]) -> bool {
        self.save(regs);
        self.read = true;
        let mut order: Vec<usize> = (0..self.keys.len()).collect();
        // Keys are distinct, so the order is total: no tie to break.
        order.sort_by(|&a, &b| self.keys[a].cmp(&self.keys[b]));
        self.order = order;
        self.at = 0;
        self.step(regs)
    }

    /// `next`: loads the following group; false past the last.
    pub fn next(&mut self, regs: &mut [Value]) -> bool {
        self.save(regs);
        self.at += 1;
        self.step(regs)
    }

    fn step(&mut self, regs: &mut [Value]) -> bool {
        match self.order.get(self.at) {
            Some(&g) => {
                self.load(g, regs);
                true
            }
            None => {
                self.current = None;
                false
            }
        }
    }

    /// The current group's key.
    pub fn key(&self) -> Option<&[u8]> {
        self.current.map(|g| self.keys[g].as_slice())
    }

    fn save(&mut self, regs: &[Value]) {
        if let Some(g) = self.current {
            let s = &mut self.saved[g];
            s.clear();
            s.extend(self.run.iter().map(|&r| regs[r].clone()));
        }
    }

    fn load(&mut self, g: usize, regs: &mut [Value]) {
        for (i, &r) in self.run.iter().enumerate() {
            regs[r] = self.saved[g][i].clone();
        }
        self.current = Some(g);
    }
}

/// The registers a group cursor's declaration names: `r4 r5 r6`, at
/// least one, each at most once (spec 2.3.5).
pub fn parse_run(text: &str, regs: usize) -> Result<Vec<usize>, String> {
    let mut run = Vec::new();
    for w in text.split(' ') {
        let n = w
            .strip_prefix('r')
            .and_then(|d| d.parse::<usize>().ok())
            .filter(|n| *n < regs && w == format!("r{n}"))
            .ok_or_else(|| format!("a group keeps registers, not '{w}'"))?;
        if run.contains(&n) {
            return Err(format!("a group keeps r{n} twice"));
        }
        run.push(n);
    }
    Ok(run)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Two groups interleaved: each keeps its own count, and `first`
    /// and `next` give them back in key order.
    #[test]
    fn groups_keep_their_registers() {
        let mut regs = vec![Value::Null, Value::Int(0)];
        let mut g = Groups::new(vec![1]);
        for k in [b"b", b"a", b"b", b"b", b"a"] {
            if !matches!(g.group(k, &mut regs), Ok(true)) {
                regs[1] = Value::Int(0);
            }
            let Value::Int(n) = regs[1] else { panic!() };
            regs[1] = Value::Int(n + 1);
        }
        assert_eq!(g.stats.groups, 2);
        assert_eq!(g.stats.probes, 4);
        let mut out = Vec::new();
        let mut on = g.first(&mut regs);
        while on {
            out.push((g.key().unwrap().to_vec(), regs[1].clone()));
            on = g.next(&mut regs);
        }
        assert_eq!(
            out,
            vec![
                (b"a".to_vec(), Value::Int(2)),
                (b"b".to_vec(), Value::Int(3))
            ]
        );
        // Read, it takes no more rows (55000).
        assert!(g.group(b"c", &mut regs).is_err());
    }

    #[test]
    fn runs_parse() {
        assert_eq!(parse_run("r1 r3", 4), Ok(vec![1, 3]));
        assert!(parse_run("r1 r1", 4).is_err());
        assert!(parse_run("r4", 4).is_err());
        assert!(parse_run("r01", 4).is_err());
        assert!(parse_run("", 4).is_err());
    }
}
