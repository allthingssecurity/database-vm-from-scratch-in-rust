//! Stored programs (spec 5.8): verified programs kept in the database
//! file, the way a jar keeps class files. They live in the catalog tree,
//! whose root the file header names (spec 4.2, offset 40), under the key
//! ('program', name), with a row of one column, the program's bytes.
//! Chapter 12 puts keyspaces in the same tree; for now it holds programs.
//!
//! A program is verified when it is stored and again every time it is
//! loaded: the file may come from anyone, and a page checksum is no seal.

use crate::verify::Verified;
use platodb_format::{Value, key, row};
use platodb_store::{BTree, Cursor, Pager, StoreError};

fn name_key(name: &str) -> Vec<u8> {
    key::encode(&[Value::Text("program".into()), Value::Text(name.into())])
}

/// Stores a verified program under its name, replacing one of the same
/// name, in a write transaction of its own. True if it replaced one.
pub fn store(pager: &mut Pager, v: &Verified<'_>) -> Result<bool, StoreError> {
    pager.begin_write()?;
    let done = (|| {
        let t = match pager.header().catalog_root {
            0 => {
                let t = BTree::create(pager)?;
                pager.update_header(|h| h.catalog_root = t.root());
                t
            }
            root => BTree::open(pager, root),
        };
        let p = v.program();
        let bytes = row::encode(&[Value::Bytes(p.encode())]);
        t.put(&name_key(&p.name), &bytes)
    })();
    match done {
        Ok(replaced) => pager.commit().map(|_| replaced),
        Err(e) => {
            pager.rollback()?;
            Err(e)
        }
    }
}

/// The bytes of the program stored under `name`, if there is one, read
/// in a read transaction of its own. Not yet loaded or verified.
pub fn fetch(
    pager: &mut Pager,
    name: &str,
) -> Result<Option<Vec<u8>>, StoreError> {
    pager.begin()?;
    let got = match pager.header().catalog_root {
        0 => Ok(None),
        root => BTree::open(pager, root).get(&name_key(name)),
    };
    pager.commit()?;
    Ok(match got? {
        Some(v) => match row::decode(&v) {
            Ok(mut cols) if cols.len() == 1 => match cols.pop() {
                Some(Value::Bytes(b)) => Some(b),
                _ => Some(v),
            },
            // Not a row of one bytes value: hand the bytes to the loader,
            // which rejects them with a reason.
            _ => Some(v),
        },
        None => None,
    })
}

/// The names and sizes of the stored programs, in name order.
pub fn list(pager: &mut Pager) -> Result<Vec<(String, usize)>, StoreError> {
    pager.begin()?;
    let mut out = Vec::new();
    let root = pager.header().catalog_root;
    let found = (|| {
        if root == 0 {
            return Ok(());
        }
        let t = BTree::open(pager, root);
        let mut c = Cursor::new(&t);
        c.seek(&name_key(""), platodb_store::Seek::Ge)?;
        while c.valid() {
            let Ok(parts) = key::decode(c.key()) else {
                break;
            };
            match parts.as_slice() {
                [(Value::Text(kind), _), (Value::Text(name), _)]
                    if kind == "program" =>
                {
                    let v = c.value()?;
                    let len = match row::decode(&v).as_deref() {
                        Ok([Value::Bytes(b)]) => b.len(),
                        _ => v.len(),
                    };
                    out.push((name.clone(), len));
                }
                _ => break,
            }
            c.next()?;
        }
        Ok(())
    })();
    pager.commit()?;
    found.map(|()| out)
}

/// A program's bytes as a stored program would hold them: for tests that
/// write a damaged or hostile program straight into the catalog.
pub fn put_raw(
    pager: &mut Pager,
    name: &str,
    bytes: &[u8],
) -> Result<(), StoreError> {
    pager.begin_write()?;
    let t = match pager.header().catalog_root {
        0 => {
            let t = BTree::create(pager)?;
            pager.update_header(|h| h.catalog_root = t.root());
            t
        }
        root => BTree::open(pager, root),
    };
    t.put(
        &name_key(name),
        &row::encode(&[Value::Bytes(bytes.to_vec())]),
    )?;
    pager.commit().map(|_| ())
}
