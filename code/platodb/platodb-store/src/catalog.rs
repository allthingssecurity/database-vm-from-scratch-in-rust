//! The catalog (spec 5.1): what a database file holds, by name. It is a
//! B+tree like any other, whose root the file header names (offset 40),
//! and it holds ordinary keys and rows. Chapter 11 put stored programs in
//! it under ('program', NAME); chapter 12 adds keyspaces:
//!
//! ```text
//! ('keyspace', NAME) -> (root, key types, value types)
//! ```
//!
//! Chapter 13 gives a keyspace that is a SQL table a fourth column, the
//! table's definition: its `CREATE TABLE` statement as platodb prints it,
//! which the SQL front end parses again to learn the column names, as
//! SQLite reads the `sql` column of `sqlite_schema`.
//!
//! A keyspace is one B+tree, found by its root page; the two text
//! columns are its schema, the types of its key's parts and of its
//! value's columns, as type names separated by spaces ('text',
//! 'int timestamp'). The store keeps them but does not read them: the
//! front ends do (chapter 12's KV API).
//!
//! Two keyspaces are built in and never listed in the catalog: `kv`,
//! the tree of chapter 5, whose root is in the header at offset 56, and
//! `catalog` itself. Neither has a schema. Every function here works
//! inside a transaction its caller began, as `BTree`'s do.

use crate::btree::BTree;
use crate::cursor::{Cursor, Seek};
use crate::{Pager, StoreError};
use platodb_format::{Value, key, row};

/// The catalog's own name, for programs that read it.
pub const CATALOG: &str = "catalog";
/// Chapter 5's keyspace, the one a file had before it had a catalog.
pub const KV: &str = "kv";

/// A keyspace as the catalog describes it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Keyspace {
    pub name: String,
    /// The root page of its tree; 0 for `kv` or `catalog` while the file
    /// has no such tree yet (no keys at all).
    pub root: u32,
    /// The type names of the key's parts and of the value's columns;
    /// None for the two built-in keyspaces, whose keys and rows are any.
    pub schema: Option<(String, String)>,
    /// For a SQL table (chapter 13): its `CREATE TABLE` statement.
    pub table: Option<String>,
}

/// Spec 5.1: 1 to 64 bytes of a-z, 0-9 and `_`, starting with a letter.
/// One case only, so `Sessions` and `sessions` cannot both exist (SQL
/// folds unquoted names to lower case, chapter 13).
pub fn check_name(name: &str) -> Result<(), String> {
    let b = name.as_bytes();
    let ok =
        |c: &u8| c.is_ascii_lowercase() || c.is_ascii_digit() || *c == b'_';
    if b.is_empty()
        || b.len() > 64
        || !b[0].is_ascii_lowercase()
        || !b.iter().all(ok)
    {
        return Err(format!(
            "invalid keyspace name \"{name}\": a name is 1 to 64 of a-z, 0-9 \
             and _, starting with a letter"
        ));
    }
    Ok(())
}

fn bad_name(name: &str) -> StoreError {
    let msg = check_name(name).err().unwrap_or_default();
    StoreError::Catalog { code: "42602", msg }
}

/// The key of a catalog entry: (kind, name), so that one kind's entries
/// sit together in name order.
pub fn entry_key(kind: &str, name: &str) -> Vec<u8> {
    key::encode(&[Value::Text(kind.into()), Value::Text(name.into())])
}

/// The catalog tree, if the file has one.
pub fn tree(pager: &Pager) -> Option<BTree<'_>> {
    match pager.header().catalog_root {
        0 => None,
        root => Some(BTree::open(pager, root)),
    }
}

/// The catalog tree, made on first use: inside a write transaction.
pub fn tree_for_write(pager: &Pager) -> Result<BTree<'_>, StoreError> {
    match tree(pager) {
        Some(t) => Ok(t),
        None => {
            let t = BTree::create(pager)?;
            pager.update_header(|h| h.catalog_root = t.root());
            Ok(t)
        }
    }
}

fn not_found(name: &str) -> StoreError {
    StoreError::Catalog {
        code: "42P01",
        msg: format!("keyspace \"{name}\" does not exist"),
    }
}

/// The keyspace called `name`, or None if there is none (spec 5.1).
pub fn lookup(
    pager: &Pager,
    name: &str,
) -> Result<Option<Keyspace>, StoreError> {
    let h = pager.header();
    let builtin = |root| {
        Ok(Some(Keyspace {
            name: name.into(),
            root,
            schema: None,
            table: None,
        }))
    };
    match name {
        KV => return builtin(h.kv_root),
        CATALOG => return builtin(h.catalog_root),
        _ => {}
    }
    let Some(t) = tree(pager) else {
        return Ok(None);
    };
    match t.get(&entry_key("keyspace", name))? {
        None => Ok(None),
        Some(v) => decode(t.root(), name, &v).map(Some),
    }
}

/// A catalog row back into a keyspace: (root int, key text, value text),
/// and for a table (chapter 13) its definition, a fourth text column.
/// Anything else is a damaged catalog, reported on its root page.
fn decode(cat: u32, name: &str, v: &[u8]) -> Result<Keyspace, StoreError> {
    let (r, k, v, table) = match row::decode(v).as_deref() {
        Ok([Value::Int(r), Value::Text(k), Value::Text(v)]) => {
            (*r, k.clone(), v.clone(), None)
        }
        Ok(
            [
                Value::Int(r),
                Value::Text(k),
                Value::Text(v),
                Value::Text(t),
            ],
        ) => (*r, k.clone(), v.clone(), Some(t.clone())),
        _ => (0, String::new(), String::new(), None),
    };
    match r {
        1.. if r <= u32::MAX as i64 => Ok(Keyspace {
            name: name.into(),
            root: r as u32,
            schema: Some((k, v)),
            table,
        }),
        _ => Err(StoreError::Corrupt {
            page: cat,
            what: format!("catalog entry of keyspace \"{name}\" is not a row"),
        }),
    }
}

/// Makes a keyspace: a new tree and its catalog entry, in the caller's
/// write transaction. Its root page never moves (chapter 5), so the
/// entry never has to change.
pub fn create(
    pager: &Pager,
    name: &str,
    key_types: &str,
    value_types: &str,
) -> Result<Keyspace, StoreError> {
    create_with(pager, name, (key_types, value_types), None)
}

/// Makes a SQL table (chapter 13): a keyspace whose catalog row also
/// keeps the table's definition, the `CREATE TABLE` text.
pub fn create_table(
    pager: &Pager,
    name: &str,
    key_types: &str,
    value_types: &str,
    definition: &str,
) -> Result<Keyspace, StoreError> {
    create_with(pager, name, (key_types, value_types), Some(definition))
}

fn create_with(
    pager: &Pager,
    name: &str,
    (key_types, value_types): (&str, &str),
    definition: Option<&str>,
) -> Result<Keyspace, StoreError> {
    check_name(name).map_err(|_| bad_name(name))?;
    if lookup(pager, name)?.is_some() {
        return Err(StoreError::Catalog {
            code: "42P07",
            msg: format!("keyspace \"{name}\" already exists"),
        });
    }
    let cat = tree_for_write(pager)?;
    let t = BTree::create(pager)?;
    let mut cols = vec![
        Value::Int(t.root() as i64),
        Value::Text(key_types.into()),
        Value::Text(value_types.into()),
    ];
    cols.extend(definition.map(|d| Value::Text(d.into())));
    cat.put(&entry_key("keyspace", name), &row::encode(&cols))?;
    Ok(Keyspace {
        name: name.into(),
        root: t.root(),
        schema: Some((key_types.into(), value_types.into())),
        table: definition.map(str::to_string),
    })
}

/// Chapter 19: a table's definition, changed in place (`ALTER TABLE ...
/// SET (layout = ...)` keeps the layout in it). Its tree stays.
pub fn set_definition(
    pager: &Pager,
    name: &str,
    definition: &str,
) -> Result<(), StoreError> {
    let ks = lookup(pager, name)?.ok_or_else(|| not_found(name))?;
    let (k, v) = ks.schema.unwrap_or_default();
    let cat = tree_for_write(pager)?;
    let cols = [
        Value::Int(ks.root as i64),
        Value::Text(k),
        Value::Text(v),
        Value::Text(definition.into()),
    ];
    cat.put(&entry_key("keyspace", name), &row::encode(&cols))?;
    Ok(())
}

/// Chapter 22: a keyspace's entry pointed at another tree, with another
/// schema and definition (`ALTER TABLE ... ADD PRIMARY KEY` rebuilds a
/// table in a new tree; TRUNCATE gives it an empty one). The caller
/// destroys the old tree; the name stays.
pub fn replace(
    pager: &Pager,
    name: &str,
    root: u32,
    (key_types, value_types): (&str, &str),
    definition: Option<&str>,
) -> Result<(), StoreError> {
    lookup(pager, name)?.ok_or_else(|| not_found(name))?;
    let cat = tree_for_write(pager)?;
    let mut cols = vec![
        Value::Int(root as i64),
        Value::Text(key_types.into()),
        Value::Text(value_types.into()),
    ];
    cols.extend(definition.map(|d| Value::Text(d.into())));
    cat.put(&entry_key("keyspace", name), &row::encode(&cols))?;
    Ok(())
}

/// Chapter 22: every key of a keyspace gone at once (TRUNCATE): a new,
/// empty tree takes the old one's place, whose pages go to the free
/// list. Returns the pages freed.
pub fn empty(pager: &Pager, name: &str) -> Result<u32, StoreError> {
    let ks = lookup(pager, name)?.ok_or_else(|| not_found(name))?;
    if ks.schema.is_none() {
        return Err(StoreError::Catalog {
            code: "42939",
            msg: format!("keyspace \"{name}\" is built in"),
        });
    }
    let t = BTree::create(pager)?;
    let (k, v) = ks.schema.unwrap_or_default();
    replace(pager, name, t.root(), (&k, &v), ks.table.as_deref())?;
    BTree::open(pager, ks.root).destroy()
}

/// Drops a keyspace: every page of its tree goes to the free list and
/// its entry leaves the catalog. Returns the pages freed. The built-in
/// keyspaces cannot be dropped.
pub fn drop(pager: &Pager, name: &str) -> Result<u32, StoreError> {
    if name == KV || name == CATALOG {
        return Err(StoreError::Catalog {
            code: "42939",
            msg: format!("keyspace \"{name}\" is built in"),
        });
    }
    let ks = lookup(pager, name)?.ok_or_else(|| not_found(name))?;
    let freed = BTree::open(pager, ks.root).destroy()?;
    let cat = tree_for_write(pager)?;
    cat.delete(&entry_key("keyspace", name))?;
    Ok(freed)
}

/// Every keyspace in name order: the built-in `kv`, if the file has its
/// tree, and those in the catalog.
pub fn list(pager: &Pager) -> Result<Vec<Keyspace>, StoreError> {
    let mut out = Vec::new();
    if pager.header().kv_root != 0 {
        out.push(Keyspace {
            name: KV.into(),
            root: pager.header().kv_root,
            schema: None,
            table: None,
        });
    }
    let Some(t) = tree(pager) else {
        return Ok(out);
    };
    let mut c = Cursor::new(&t);
    c.seek(&entry_key("keyspace", ""), Seek::Ge)?;
    while c.valid() {
        let name = match key::decode(c.key()).as_deref() {
            Ok([(Value::Text(kind), _), (Value::Text(name), _)])
                if kind == "keyspace" =>
            {
                name.clone()
            }
            _ => break,
        };
        out.push(decode(t.root(), &name, &c.value()?)?);
        c.next()?;
    }
    out.sort_by(|a, b| a.name.cmp(&b.name));
    Ok(out)
}

/// The roots of every tree in the file, catalog first: what `platodb
/// check` walks.
pub fn roots(pager: &Pager) -> Result<Vec<u32>, StoreError> {
    let h = pager.header();
    let mut out: Vec<u32> = [h.catalog_root, h.kv_root]
        .into_iter()
        .filter(|&r| r != 0)
        .collect();
    for ks in list(pager)? {
        if ks.name != KV {
            out.push(ks.root);
        }
    }
    Ok(out)
}

/// For callers that need a keyspace that must exist.
pub fn require(pager: &Pager, name: &str) -> Result<Keyspace, StoreError> {
    lookup(pager, name)?.ok_or_else(|| not_found(name))
}
