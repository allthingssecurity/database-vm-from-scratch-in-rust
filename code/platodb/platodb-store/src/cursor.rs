//! A cursor: a position in a tree's key order, moved by seeking to a key
//! and stepping to the next or previous one. It is the operation every
//! later chapter compiles to (spec 8.2.7 in chapter 9).
//!
//! The position is a stack of (page, index) pairs from the root to a leaf
//! cell, as in SQLite's BtCursor (`apPage[]` and `aiIdx[]`). Leaves have
//! no sibling links: stepping off the end of a leaf goes back up the stack
//! to the parent and down the next child. The cursor pins nothing between
//! calls; it copies its current key, and if any page changed since it
//! last looked (the pager's generation moved), it seeks to that key again.

use crate::btree::{BTree, MAX_DEPTH};
use crate::node::Node;
use crate::{PageRef, StoreError};

pub struct Cursor<'t> {
    tree: &'t BTree<'t>,
    /// Interior pages from the root down, with the child index taken,
    /// then the leaf with the cell index. Empty when not positioned.
    stack: Vec<(u32, usize)>,
    key: Vec<u8>,
    generation: u64,
    /// Read leaves with the pool's read-once path (a full scan).
    once: bool,
}

/// A cursor without its tree: where it was, as page numbers and its
/// key, and nothing borrowed. A paused program keeps one per cursor
/// between two calls of `step` (chapter 13), and `Cursor::resume` puts
/// it back on its tree. Since a cursor pins no page between calls, and
/// seeks to its key again if any page changed, this costs a move.
pub struct Parked {
    stack: Vec<(u32, usize)>,
    key: Vec<u8>,
    generation: u64,
    once: bool,
}

/// Which way `seek` lands when the key is not in the tree.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Seek {
    /// The first key >= the given one.
    Ge,
    /// The last key <= the given one.
    Le,
}

impl<'t> Cursor<'t> {
    pub fn new(tree: &'t BTree<'t>) -> Cursor<'t> {
        Cursor {
            tree,
            stack: Vec::new(),
            key: Vec::new(),
            generation: 0,
            once: false,
        }
    }

    /// A cursor for a scan that reads each leaf once: leaves come through
    /// `Pager::get_once`, so the scan does not push hot pages out of the
    /// buffer pool (chapter 4).
    pub fn scan(tree: &'t BTree<'t>) -> Cursor<'t> {
        Cursor {
            once: true,
            ..Cursor::new(tree)
        }
    }

    /// Lets go of the tree, keeping the position (chapter 13).
    pub fn park(self) -> Parked {
        Parked {
            stack: self.stack,
            key: self.key,
            generation: self.generation,
            once: self.once,
        }
    }

    /// A parked cursor back on its tree: the same tree it was parked
    /// from, opened again in the same transaction.
    pub fn resume(tree: &'t BTree<'t>, p: Parked) -> Cursor<'t> {
        Cursor {
            tree,
            stack: p.stack,
            key: p.key,
            generation: p.generation,
            once: p.once,
        }
    }

    pub fn valid(&self) -> bool {
        !self.stack.is_empty()
    }

    /// The current key. Only meaningful while `valid()`.
    pub fn key(&self) -> &[u8] {
        &self.key
    }

    /// The current value, read from the leaf and any overflow pages.
    pub fn value(&mut self) -> Result<Vec<u8>, StoreError> {
        self.restore()?;
        let &(pgno, i) = self.stack.last().expect("cursor is positioned");
        let page = self.page(pgno, true)?;
        let n = Node::read(&page[..], pgno)?;
        self.tree.read_value(&n, i, self.once)
    }

    /// The value under the cursor's key, or None if a write since the
    /// cursor got there deleted that key. The cursor stays where it was,
    /// on the hole the key left, so `next` and `prev` still go on from
    /// there (spec 2.3). `value` would move to the next key instead, or
    /// find none and panic: chapter 10's VM did that (chapter 11).
    pub fn value_if_present(&mut self) -> Result<Option<Vec<u8>>, StoreError> {
        if self.valid() && self.generation != self.tree.pager.generation() {
            let (stack, key) = (self.stack.clone(), self.key.clone());
            let generation = self.generation;
            self.seek(&key, Seek::Ge)?;
            if !self.valid() || self.key != key {
                (self.stack, self.key) = (stack, key);
                self.generation = generation;
                return Ok(None);
            }
        }
        self.value().map(Some)
    }

    fn page(&self, pgno: u32, leaf: bool) -> Result<PageRef<'t>, StoreError> {
        let pager = self.tree.pager;
        if self.once && leaf {
            pager.get_once(pgno)
        } else {
            pager.get(pgno)
        }
    }

    /// Goes down from the page on top of the stack (or the root) to a
    /// leaf, taking the first child at each level (`last` false) or the
    /// last; ends on the first or last cell of that leaf.
    fn down(&mut self, last: bool) -> Result<(), StoreError> {
        let mut pgno = match self.stack.last() {
            None => self.tree.root,
            Some(&(p, i)) => {
                let page = self.page(p, false)?;
                Node::read(&page[..], p)?.child(i)?
            }
        };
        loop {
            if self.stack.len() > MAX_DEPTH {
                return Err(StoreError::Corrupt {
                    page: pgno,
                    what: "tree deeper than 20 levels".into(),
                });
            }
            let page = self.page(pgno, true)?;
            let n = Node::read(&page[..], pgno)?;
            let i = if last { n.cells() } else { 0 };
            if n.is_leaf() {
                self.stack.push((pgno, i.saturating_sub(last as usize)));
                // Only an empty root leaf has no cells.
                return if n.cells() == 0 {
                    self.stack.clear();
                    Ok(())
                } else {
                    self.load_key()
                };
            }
            self.stack.push((pgno, i));
            pgno = n.child(i)?;
        }
    }

    fn load_key(&mut self) -> Result<(), StoreError> {
        let &(pgno, i) = self.stack.last().expect("positioned");
        let page = self.page(pgno, true)?;
        let key = Node::read(&page[..], pgno)?.key(i)?;
        self.key.clear();
        self.key.extend_from_slice(key);
        self.generation = self.tree.pager.generation();
        Ok(())
    }

    /// Positions on the smallest key; invalid if the tree is empty.
    pub fn first(&mut self) -> Result<(), StoreError> {
        self.stack.clear();
        self.down(false)
    }

    /// Positions on the largest key; invalid if the tree is empty.
    pub fn last(&mut self) -> Result<(), StoreError> {
        self.stack.clear();
        self.down(true)
    }

    /// Positions on `key` if it is there, otherwise on its neighbour in
    /// the direction `how` says; invalid if there is none.
    pub fn seek(&mut self, key: &[u8], how: Seek) -> Result<(), StoreError> {
        let (path, leaf) = self.tree.descend(key)?;
        self.stack = path.iter().map(|s| (s.pgno, s.idx)).collect();
        let (n, i) = {
            let page = self.page(leaf, true)?;
            let n = Node::read(&page[..], leaf)?;
            (n.cells(), n.search(key)?)
        };
        match (i, how) {
            (Ok(i), _) => {
                self.stack.push((leaf, i));
                self.load_key()
            }
            (Err(i), Seek::Ge) => {
                self.stack.push((leaf, i));
                if i < n {
                    self.load_key()
                } else {
                    self.step(true)
                }
            }
            (Err(i), Seek::Le) => {
                if i > 0 {
                    self.stack.push((leaf, i - 1));
                    self.load_key()
                } else {
                    self.stack.push((leaf, 0));
                    self.step(false)
                }
            }
        }
    }

    /// Moves to the next key; invalid after the last one. Named after the
    /// instruction (spec 8.2.7); a step that can fail is no `Iterator`.
    #[allow(clippy::should_implement_trait)]
    pub fn next(&mut self) -> Result<(), StoreError> {
        if self.generation != self.tree.pager.generation() {
            // Pages changed: find the first key after ours again.
            let key = std::mem::take(&mut self.key);
            self.seek(&key, Seek::Ge)?;
            if !self.valid() || self.key != key {
                return Ok(());
            }
        }
        self.step(true)
    }

    /// Moves to the previous key; invalid before the first one.
    pub fn prev(&mut self) -> Result<(), StoreError> {
        if self.generation != self.tree.pager.generation() {
            let key = std::mem::take(&mut self.key);
            self.seek(&key, Seek::Le)?;
            if !self.valid() || self.key != key {
                return Ok(());
            }
        }
        self.step(false)
    }

    /// One cell forward or back, climbing the stack when the leaf ends.
    fn step(&mut self, forward: bool) -> Result<(), StoreError> {
        let Some((pgno, i)) = self.stack.pop() else {
            return Ok(());
        };
        let cells = {
            let page = self.page(pgno, true)?;
            Node::read(&page[..], pgno)?.cells()
        };
        if forward && i + 1 < cells {
            self.stack.push((pgno, i + 1));
            return self.load_key();
        }
        if !forward && i > 0 && i <= cells {
            self.stack.push((pgno, i - 1));
            return self.load_key();
        }
        // Up until an interior page has a child on that side, then down.
        while let Some((p, i)) = self.stack.pop() {
            let cells = {
                let page = self.page(p, false)?;
                Node::read(&page[..], p)?.cells()
            };
            if forward && i < cells {
                self.stack.push((p, i + 1));
                return self.down(false);
            }
            if !forward && i > 0 {
                self.stack.push((p, i - 1));
                return self.down(true);
            }
        }
        Ok(())
    }

    /// Re-finds the current key if the tree changed since it was read.
    fn restore(&mut self) -> Result<(), StoreError> {
        if self.valid() && self.generation != self.tree.pager.generation() {
            let key = std::mem::take(&mut self.key);
            self.seek(&key, Seek::Ge)?;
        }
        Ok(())
    }
}
