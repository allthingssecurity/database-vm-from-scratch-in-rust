//! A secondary index (chapter 14): a keyspace of its own whose keys are
//! the indexed columns of each row, so the rows with a given value are
//! found by a seek instead of a walk over the table (spec 5.3).
//!
//! The layout, for an index on columns `c1..cn` of a table whose primary
//! key is `k1..km`:
//!
//! - key: `(c1, ..., cn, k1, ..., km)`, each `ci` ascending or
//!   descending as declared. The key columns make every entry unique,
//!   even when two rows share their indexed values.
//! - value: a row of one column, the table's encoded key: what a seek in
//!   the table needs to fetch the row (`index_seek`, spec 9.2).
//!
//! A UNIQUE index leaves the key columns out of the key when no indexed
//! column is NULL: the key is `(c1, ..., cn)`, so a second row with the
//! same values is the same key, and `insert` refuses it with 23505, the
//! store's own check. NULL is not equal to NULL, so rows with a NULL in
//! an indexed column never clash, and they keep the key columns in the
//! key to stay apart. CockroachDB lays out its unique indexes this way.
//!
//! Chapter 16: a term may be a path of a document column,
//! `JSON_VALUE(doc, '$.city')`: a **path index**. Its entries hold the
//! path's value in each document, computed when the row is written, as
//! an index on an expression does in PostgreSQL and SQLite. The term is
//! a virtual column of the table (`table::Virtual`), so everything
//! above holds for it as for a stored column.

use crate::SqlError;
use crate::ast::{CreateIndex, Kind, Stmt};
use crate::table::{Place, Table};
use platodb_format::key::{self, Dir};
use platodb_format::{Value, row};

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Index {
    pub name: String,
    pub table: String,
    pub unique: bool,
    /// The indexed columns, by index into the table's columns, each with
    /// its direction. A path is a virtual column (chapter 16).
    pub columns: Vec<(usize, Dir)>,
}

impl Index {
    /// Checks a `CREATE INDEX` against its table. A path term adds its
    /// virtual column to the table, if the table has none for it yet.
    pub fn new(c: &CreateIndex, t: &mut Table) -> Result<Index, SqlError> {
        let mut columns = Vec::new();
        for (term, desc) in &c.columns {
            let n = match &term.kind {
                Kind::Column(None, name) => t
                    .columns
                    .iter()
                    .position(|x| x.name == name.name)
                    .ok_or_else(|| {
                        SqlError::new(
                            "42703",
                            format!("column \"{}\" does not exist", name.name),
                            name.pos.0,
                        )
                    })?,
                Kind::Json(j) => {
                    let v = crate::json::index_term(j, t, term.pos)?;
                    t.virtual_for(v)
                }
                _ => {
                    return Err(SqlError::new(
                        "0A000",
                        "platodb indexes columns, and paths with \
                         JSON_VALUE",
                        term.pos.0,
                    ));
                }
            };
            let dir = if *desc { Dir::Desc } else { Dir::Asc };
            columns.push((n, dir));
        }
        Ok(Index {
            name: c.name.name.clone(),
            table: t.name.clone(),
            unique: c.unique,
            columns,
        })
    }

    /// The index from the definition the catalog keeps, and its table.
    pub fn parse(definition: &str, t: &mut Table) -> Result<Index, SqlError> {
        match crate::parser::parse(definition)? {
            Stmt::CreateIndex(c) => Index::new(&c, t),
            _ => Err(SqlError::new(
                "XX001",
                format!("not an index definition: {definition}"),
                0,
            )),
        }
    }

    /// The table an index definition names, without its table.
    pub fn table_of(definition: &str) -> Option<String> {
        match crate::parser::parse(definition) {
            Ok(Stmt::CreateIndex(c)) => Some(c.table.name),
            _ => None,
        }
    }

    pub fn definition(&self, t: &Table) -> String {
        let cols: Vec<String> = self
            .columns
            .iter()
            .map(|&(c, d)| {
                let term = match t.virtual_of(c) {
                    Some(v) => v.text(t),
                    None => crate::ast::Ident {
                        name: t.columns[c].name.clone(),
                        pos: crate::ast::Pos(0),
                    }
                    .to_string(),
                };
                format!("{term}{}", if d == Dir::Desc { " DESC" } else { "" })
            })
            .collect();
        let u = if self.unique { "UNIQUE " } else { "" };
        let name = crate::ast::Ident {
            name: self.name.clone(),
            pos: crate::ast::Pos(0),
        };
        let table = crate::ast::Ident {
            name: t.name.clone(),
            pos: crate::ast::Pos(0),
        };
        format!("CREATE {u}INDEX {name} ON {table} ({})", cols.join(", "))
    }

    /// The keyspace's schema: the indexed columns, then the key columns
    /// (a unique index's key may stop before them), and one bytes column.
    pub fn key_types(&self, t: &Table) -> String {
        let mut v: Vec<&str> =
            self.columns.iter().map(|&(c, _)| t.ty(c).name()).collect();
        v.extend(t.key.iter().map(|&k| t.columns[k].ty.name()));
        v.join(" ")
    }

    pub fn reads(&self, col: usize) -> bool {
        self.columns.iter().any(|&(c, _)| c == col)
    }

    /// The entry of one row, from the row's key and value as the table
    /// stores them: what `CREATE INDEX` writes for the rows already
    /// there, and what `platodb check` expects to find. The programs
    /// that INSERT, UPDATE and DELETE compute the same bytes with
    /// instructions; the check proves that they agree.
    pub fn entry(
        &self,
        t: &Table,
        tkey: &[u8],
        tval: &[u8],
    ) -> Result<(Vec<u8>, Vec<u8>), String> {
        let k = key::decode(tkey).map_err(|e| e.to_string())?;
        let v = row::decode(tval).map_err(|e| e.to_string())?;
        let stored = |c: usize| match t.place(c) {
            Place::Key(n) => k.get(n as usize).map(|x| x.0.clone()),
            Place::Value(n) => {
                Some(v.get(n as usize).cloned().unwrap_or(Value::Null))
            }
        };
        // Chapter 16: a path's value, computed by the VM's path
        // evaluator here, by instructions in the programs that write.
        let col = |c: usize| match t.virtual_of(c) {
            None => stored(c),
            Some(x) => {
                let path = platodb_vm::jsonpath::Path::parse(&x.path).ok()?;
                Some(platodb_vm::json_value(&stored(x.doc)?, &path, x.ty))
            }
        };
        let mut parts = Vec::new();
        for &(c, d) in &self.columns {
            parts.push((col(c).ok_or("short key")?, d));
        }
        let null = parts.iter().any(|p| p.0 == Value::Null);
        if !self.unique || null {
            for &kc in &t.key {
                parts.push((col(kc).ok_or("short key")?, Dir::Asc));
            }
        }
        let ikey = key::encode_dir(&parts);
        let ival = row::encode(&[Value::Bytes(tkey.to_vec())]);
        Ok((ikey, ival))
    }
}
