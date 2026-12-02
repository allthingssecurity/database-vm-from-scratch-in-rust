//! A connection: one handle on a database file, with transactions (spec
//! 12.1). Each connection opens its own file handles, so its locks are
//! its own, whether the other connection is in another thread or in
//! another process.
//!
//! Without `begin`, every call is its own transaction (autocommit). With
//! `begin`, the snapshot is taken at the first read, as SQLite's `BEGIN`
//! (deferred) does; the first write then needs the writer lock and a
//! snapshot that is still the newest. `begin_write` takes the writer
//! lock at once, like SQLite's `BEGIN IMMEDIATE`. Until chapter 12 a file
//! has one key-value tree, whose root the file header records.

use crate::{BTree, Cursor, Options, Pager, StoreError, Vfs};
use std::path::Path;

pub struct Connection {
    pager: Pager,
    /// `begin` was called and neither `commit` nor `rollback` yet.
    explicit: bool,
}

/// Every key and value of the tree, in key order.
pub type Pairs = Vec<(Vec<u8>, Vec<u8>)>;

impl Connection {
    pub fn open(
        vfs: &dyn Vfs,
        path: &Path,
        opts: Options,
    ) -> Result<Connection, StoreError> {
        Ok(Connection {
            pager: Pager::open(vfs, path, opts)?,
            explicit: false,
        })
    }

    pub fn create(
        vfs: &dyn Vfs,
        path: &Path,
        opts: Options,
    ) -> Result<Connection, StoreError> {
        Ok(Connection {
            pager: Pager::create(vfs, path, opts)?,
            explicit: false,
        })
    }

    pub fn pager(&self) -> &Pager {
        &self.pager
    }

    pub fn pager_mut(&mut self) -> &mut Pager {
        &mut self.pager
    }

    /// Starts a transaction; its snapshot is taken at its first read.
    pub fn begin(&mut self) -> Result<(), StoreError> {
        if self.explicit {
            return Err(StoreError::InTransaction);
        }
        self.explicit = true;
        Ok(())
    }

    /// Starts a write transaction: the writer lock now, or `Busy`.
    pub fn begin_write(&mut self) -> Result<(), StoreError> {
        if self.explicit {
            return Err(StoreError::InTransaction);
        }
        self.pager.begin_write()?;
        self.explicit = true;
        Ok(())
    }

    pub fn commit(&mut self) -> Result<(), StoreError> {
        self.explicit = false;
        self.pager.commit().map(|_| ())
    }

    pub fn rollback(&mut self) -> Result<(), StoreError> {
        self.explicit = false;
        self.pager.rollback()
    }

    /// The tree, inside a read or a write transaction.
    fn tree(&self, write: bool) -> Result<Option<BTree<'_>>, StoreError> {
        if write {
            self.pager.begin_write()?;
        } else {
            self.pager.begin()?;
        }
        Ok(match self.pager.header().kv_root {
            0 if write => {
                let t = BTree::create(&self.pager)?;
                self.pager.update_header(|h| h.kv_root = t.root());
                Some(t)
            }
            0 => None,
            root => Some(BTree::open(&self.pager, root)),
        })
    }

    /// Without `begin`, the call was a transaction of its own: commit it,
    /// or roll it back if it failed.
    fn finish<T>(&mut self, r: Result<T, StoreError>) -> Result<T, StoreError> {
        if self.explicit {
            return r;
        }
        match r {
            Ok(v) => {
                self.pager.commit()?;
                Ok(v)
            }
            Err(e) => {
                self.pager.rollback()?;
                Err(e)
            }
        }
    }

    pub fn get(&mut self, key: &[u8]) -> Result<Option<Vec<u8>>, StoreError> {
        let r = self.tree(false).and_then(|t| match t {
            Some(t) => t.get(key),
            None => Ok(None),
        });
        self.finish(r)
    }

    pub fn put(&mut self, key: &[u8], value: &[u8]) -> Result<(), StoreError> {
        let r = self
            .tree(true)
            .and_then(|t| t.expect("created").put(key, value).map(|_| ()));
        self.finish(r)
    }

    /// Returns whether the key was there.
    pub fn delete(&mut self, key: &[u8]) -> Result<bool, StoreError> {
        let r = self
            .tree(true)
            .and_then(|t| t.expect("created").delete(key));
        self.finish(r)
    }

    /// Every pair, in key order.
    pub fn scan(&mut self) -> Result<Pairs, StoreError> {
        let r = self.tree(false).and_then(|t| {
            let mut all = Pairs::new();
            let Some(t) = t else {
                return Ok(all);
            };
            let mut c = Cursor::new(&t);
            c.first()?;
            while c.valid() {
                all.push((c.key().to_vec(), c.value()?));
                c.next()?;
            }
            Ok(all)
        });
        self.finish(r)
    }

    /// Closes the connection (see `Pager::close`).
    pub fn close(self) -> Result<(), StoreError> {
        self.pager.close()
    }
}
