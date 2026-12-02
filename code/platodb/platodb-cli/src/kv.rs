//! `platodb kv`: one B+tree in a file, through the command line. The key
//! is one platodb literal, encoded as a one-component key (chapter 3);
//! the value is a row of literals. Chapter 12 turns this into the KV front
//! end with named keyspaces; until then a file has one tree, whose root
//! the file header records (spec 4.2, offset 56). Each command is one
//! transaction: it commits, then closes (a checkpoint, chapter 6).

use crate::inspect::options;
use platodb_format::key::{self, Dir};
use platodb_format::literal::{parse_key_part, parse_value};
use platodb_format::{Value, row};
use platodb_store::{BTree, Cursor, OsVfs, Pager, Seek};
use std::path::Path;

pub fn open(path: &str) -> Result<Pager, String> {
    Pager::open(&OsVfs, Path::new(path), options())
        .map_err(|e| format!("{path}: {e}"))
}

/// The file's tree, created on first use when `create` is set.
pub fn tree<'p>(pager: &'p Pager, create: bool) -> Result<BTree<'p>, String> {
    // The header is read inside the transaction (chapter 7): another
    // connection may have created the tree since this one opened.
    let begun = if create {
        pager.begin_write()
    } else {
        pager.begin()
    };
    begun.map_err(|e| e.to_string())?;
    match pager.header().kv_root {
        0 if create => {
            let t = BTree::create(pager).map_err(|e| e.to_string())?;
            pager.update_header(|h| h.kv_root = t.root());
            Ok(t)
        }
        0 => Err("the file has no key-value tree yet".to_string()),
        root => Ok(BTree::open(pager, root)),
    }
}

fn key_arg(s: &str) -> Result<Vec<u8>, String> {
    let (v, d) = parse_key_part(s)?;
    Ok(key::encode_dir(&[(v, d)]))
}

/// A key for people: the tuple it decodes to; a separator that is a cut-
/// off text key as the text so far; anything else in hex.
pub fn show_key(k: &[u8]) -> String {
    if let Ok(parts) = key::decode(k) {
        let s: Vec<String> = parts
            .iter()
            .map(|(v, d)| match d {
                Dir::Asc => v.to_string(),
                Dir::Desc => format!("desc:{v}"),
            })
            .collect();
        return format!("({})", s.join(", "));
    }
    if let Some((&0x30, rest)) = k.split_first()
        && rest.iter().all(|b| b.is_ascii_graphic())
    {
        return format!("'{}'..", String::from_utf8_lossy(rest));
    }
    format!("x'{}'", key::hex(k))
}

pub fn show_value(v: &[u8]) -> String {
    match row::decode(v) {
        Ok(vals) => {
            let s: Vec<String> = vals.iter().map(Value::to_string).collect();
            format!("({})", s.join(", "))
        }
        Err(_) => format!("x'{}' ({} bytes)", key::hex(v), v.len()),
    }
}

/// A value for a scan listing: long ones cut to their first bytes.
pub fn show_short(v: &[u8]) -> String {
    match v.len() {
        0..=64 => show_value(v),
        n => format!("x'{}'.. ({n} bytes)", key::hex(&v[..16])),
    }
}

pub fn run(args: &[String]) -> Result<(), String> {
    let (cmd, path, rest) = match args {
        [c, p, rest @ ..] => (c.as_str(), p.as_str(), rest),
        _ => return Err("usage: platodb kv put|get|del|scan FILE ...".into()),
    };
    let err = |e: platodb_store::StoreError| e.to_string();
    let mut pager = open(path)?;
    match (cmd, rest) {
        ("put", [k, values @ ..]) if !values.is_empty() => {
            let vals: Vec<Value> = values
                .iter()
                .map(|v| parse_value(v))
                .collect::<Result<_, _>>()?;
            let t = tree(&pager, true)?;
            let replaced =
                t.put(&key_arg(k)?, &row::encode(&vals)).map_err(err)?;
            println!("{}", if replaced { "replaced" } else { "inserted" });
        }
        ("get", [k]) => {
            match tree(&pager, false)?.get(&key_arg(k)?).map_err(err)? {
                Some(v) => println!("{}", show_value(&v)),
                None => return Err(format!("no key {k}")),
            }
        }
        ("del", [k]) => {
            let t = tree(&pager, false)?;
            let had = t.delete(&key_arg(k)?).map_err(err)?;
            println!("{}", if had { "deleted" } else { "not found" });
        }
        ("scan", opts) => scan(&pager, opts)?,
        _ => return Err(format!("bad arguments for kv {cmd}")),
    }
    pager.commit().map_err(err)?;
    pager.close().map_err(err)?;
    Ok(())
}

/// `kv scan FILE [from=KEY] [to=KEY] [reverse=yes] [limit=N]`: the keys
/// from `from` (included) to `to` (excluded), in order or backwards.
fn scan(pager: &Pager, opts: &[String]) -> Result<(), String> {
    let (mut from, mut to, mut reverse, mut limit) =
        (None, None, false, u64::MAX);
    for a in opts {
        match a.split_once('=') {
            Some(("from", k)) => from = Some(key_arg(k)?),
            Some(("to", k)) => to = Some(key_arg(k)?),
            Some(("reverse", v)) => reverse = v == "yes",
            Some(("limit", n)) => limit = n.parse().map_err(|_| "bad limit")?,
            _ => return Err(format!("unknown scan setting '{a}'")),
        }
    }
    let t = tree(pager, false)?;
    let mut c = Cursor::new(&t);
    let e = |e: platodb_store::StoreError| e.to_string();
    match (reverse, &from, &to) {
        (false, Some(f), _) => c.seek(f, Seek::Ge).map_err(e)?,
        (false, None, _) => c.first().map_err(e)?,
        (true, _, Some(t)) => {
            c.seek(t, Seek::Le).map_err(e)?;
            if c.valid() && c.key() == &t[..] {
                c.prev().map_err(e)?;
            }
        }
        (true, _, None) => c.last().map_err(e)?,
    }
    let mut n = 0;
    while c.valid() && n < limit {
        let k = c.key().to_vec();
        let inside = if reverse {
            from.as_ref().is_none_or(|f| &k >= f)
        } else {
            to.as_ref().is_none_or(|t| &k < t)
        };
        if !inside {
            break;
        }
        println!("{} => {}", show_key(&k), show_short(&c.value().map_err(e)?));
        n += 1;
        if reverse {
            c.prev().map_err(e)?;
        } else {
            c.next().map_err(e)?;
        }
    }
    println!("{}", count(n, "key"));
    Ok(())
}

/// "1 key", "2 keys".
pub fn count(n: u64, word: &str) -> String {
    if n == 1 {
        format!("1 {word}")
    } else {
        format!("{n} {word}s")
    }
}
