//! The text form of the library's operations, one command a line: what
//! `platodb kv`, `platodb keyspace` and the conformance suite's `kv/`
//! cases type. Each command maps to one call of the API, so the text
//! and the Rust code run the same programs.
//!
//! ```text
//! create NAME key=TYPE,... [value=TYPE,...]   a keyspace with a schema
//! drop NAME                                    drop a keyspace
//! keyspaces                                    list them
//! get|put|del|scan|batch ...                   a KV request (kv::parse)
//! explain REQUEST...                           its program, as assembly
//! store NAME                                   keep a program in the file
//! run NAME [ARG...] | call NAME [ARG...]       run a program, by source
//!                                              or stored
//! ```

use crate::{Database, Error, Result, Source, Stats, Type, Value, kv};
use platodb_format::literal::parse_value;

/// What a command printed: lines, and the counts of a run, if it ran a
/// program.
#[derive(Debug, Default)]
pub struct Out {
    pub lines: Vec<String>,
    pub stats: Option<Stats>,
}

fn row_text(row: &[Value]) -> String {
    let s: Vec<String> = row.iter().map(Value::to_string).collect();
    format!("({})", s.join(", "))
}

fn type_list(s: &str) -> Result<Vec<Type>> {
    s.split(',')
        .filter(|t| !t.is_empty())
        .map(|t| {
            Type::from_name(t)
                .ok_or_else(|| Error::Usage(format!("no type {t}")))
        })
        .collect()
}

/// A keyspace's line in a listing: its name and schema.
pub fn keyspace_line(ks: &crate::Keyspace) -> String {
    match &ks.schema {
        Some((k, v)) => format!(
            "{} ({}) -> ({})",
            ks.name,
            k.replace(' ', ", "),
            v.replace(' ', ", ")
        ),
        None => format!("{} (any) -> (any)", ks.name),
    }
}

/// Runs one command. `source` gives the assembly of a program named in
/// `run` and `store` (a file beside the script, for the suite).
pub fn command(
    db: &Database,
    ws: &[String],
    source: &dyn Fn(&str) -> Option<String>,
) -> Result<Out> {
    let usage = |m: &str| Error::Usage(m.to_string());
    let mut out = Out::default();
    let rows = |src: Source, args: &[Value], out: &mut Out| {
        let mut lines = Vec::new();
        let r = db.exec(src, args, |row| lines.push(row_text(row)));
        out.lines.append(&mut lines);
        out.stats = Some(r?);
        Ok::<(), Error>(())
    };
    let program = |name: &str| {
        source(name).ok_or_else(|| Error::Usage(format!("no program {name}")))
    };
    let args = |ws: &[String]| -> Result<Vec<Value>> {
        ws.iter()
            .map(|w| parse_value(w).map_err(Error::Usage))
            .collect()
    };
    match ws {
        [c, name, opts @ ..] if c == "create" => {
            let (mut key, mut value) = (None, Vec::new());
            for o in opts {
                match o.split_once('=') {
                    Some(("key", t)) => key = Some(type_list(t)?),
                    Some(("value", t)) => value = type_list(t)?,
                    _ => return Err(usage("create NAME key=T,.. value=T,..")),
                }
            }
            let key = key.ok_or_else(|| usage("create NAME key=T,.."))?;
            let ks = db.create_keyspace(name, &key, &value)?;
            out.lines.push(format!("created {}", keyspace_line(&ks)));
        }
        [c, name] if c == "drop" => {
            db.drop_keyspace(name)?;
            out.lines.push(format!("dropped {name}"));
        }
        [c] if c == "keyspaces" => {
            for ks in db.keyspaces()? {
                out.lines.push(keyspace_line(&ks));
            }
        }
        [c, req @ ..] if c == "explain" => {
            let (op, _) = kv::parse(req)?;
            let text = db.explain(op)?;
            out.lines.extend(text.lines().map(str::to_string));
        }
        [c, name] if c == "store" => {
            db.store_program(Source::Asm(program(name)?))?;
            out.lines.push(format!("stored {name}"));
        }
        [c, name, rest @ ..] if c == "run" => {
            rows(Source::Asm(program(name)?), &args(rest)?, &mut out)?;
        }
        [c, name, rest @ ..] if c == "call" => {
            rows(Source::stored(name), &args(rest)?, &mut out)?;
        }
        req => {
            let (op, a) = kv::parse(req)?;
            rows(op.into(), &a, &mut out)?;
        }
    }
    Ok(out)
}
