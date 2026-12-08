//! A table as the binder sees it: named, typed columns and the columns
//! of its primary key. A table is a keyspace (chapter 12) whose key is
//! the primary key's columns and whose value is the other columns, in
//! order (spec 5.2). The catalog keeps its definition as SQL text, which
//! `Table::parse` reads back, as SQLite reads `sqlite_schema.sql`.

use crate::SqlError;
use crate::ast::{ColumnDef, CreateTable, Ident, Pos, Stmt, TypeName};
use platodb_format::{Value, key, row};
use platodb_vm::program::Type;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Column {
    pub name: String,
    pub ty: Type,
    /// NOT NULL, written or implied: every primary key column is NOT
    /// NULL (chapter 14), as in PostgreSQL.
    pub not_null: bool,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Table {
    pub name: String,
    pub columns: Vec<Column>,
    /// The primary key's columns, by index into `columns`, in key order.
    pub key: Vec<usize>,
    /// Chapter 16: columns no row stores, each a path of a document
    /// column: `JSON_VALUE(doc, '$.city')`. A path index makes one, so
    /// that the planner sees the path as one more column of the table.
    /// They are numbered after the stored columns: virtual column `j`
    /// is column `columns.len() + j`.
    pub virt: Vec<Virtual>,
    /// Chapter 19: whether its rows are kept a second time as columns.
    pub layout: Layout,
    /// Chapter 22: declared without a primary key. Its key is then a
    /// hidden column, `rowid`, the last of `columns`: an integer one
    /// more than the largest in the table, given by INSERT (SQLite's
    /// rowid tables). `*` does not show it.
    pub rowid: bool,
}

/// Chapter 22: the hidden key column of a table without a primary key.
pub const ROWID: &str = "rowid";

/// Chapter 19: a table's layout (`WITH (layout = ...)`). Its rows are
/// always in its keyspace, in key order; a column copy (spec 5.7) may
/// keep them a second time, column by column, in the same transactions.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Layout {
    /// The database decides, from how the table is used: a copy while
    /// it is mostly scanned, none while it is mostly written.
    #[default]
    Auto,
    /// Rows only: never a copy.
    Rows,
    /// Rows and always a copy.
    Columnar,
}

impl Layout {
    pub fn name(self) -> &'static str {
        match self {
            Layout::Auto => "auto",
            Layout::Rows => "rows",
            Layout::Columnar => "columnar",
        }
    }

    /// PostgreSQL's 22023 for a value an option does not take.
    pub fn parse(l: &Ident) -> Result<Layout, SqlError> {
        match l.name.as_str() {
            "auto" => Ok(Layout::Auto),
            "rows" => Ok(Layout::Rows),
            "columnar" => Ok(Layout::Columnar),
            other => Err(SqlError::new(
                "22023",
                format!(
                    "invalid value for parameter \"layout\": \"{other}\" \
                     (auto, rows or columnar)"
                ),
                l.pos.0,
            )),
        }
    }
}

/// A virtual column (chapter 16): `JSON_VALUE(doc, path RETURNING ty)`
/// with NULL ON EMPTY and NULL ON ERROR, `doc` a stored column.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Virtual {
    pub doc: usize,
    /// The path's canonical text (`jsonpath::Path`'s Display).
    pub path: String,
    pub ty: Type,
}

/// Where a column's value is stored.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Place {
    /// Part `n` of the key.
    Key(u32),
    /// Column `n` of the row under the key.
    Value(u32),
}

/// SQL's type names to platodb's six types. platodb has one integer and
/// one floating-point type, so `smallint` and `real` are 64 bits here.
pub fn sql_type(t: &TypeName) -> Result<Type, SqlError> {
    Ok(match t.name.as_str() {
        "int" | "integer" | "bigint" | "smallint" | "int8" => Type::Int,
        "float" | "double precision" | "float8" | "real" => Type::Float,
        // Chapter 22: `char(n)` too, not padded (PostgreSQL pads it with
        // spaces to n characters).
        "text" | "varchar" | "char" => Type::Text,
        "bool" | "boolean" => Type::Bool,
        "bytes" | "bytea" | "blob" => Type::Bytes,
        "timestamp" => Type::Timestamp,
        // Chapter 16: one document type. PostgreSQL's jsonb is the
        // closer of its two (a binary form, keys sorted), and scripts
        // written for it run here unchanged.
        "json" | "jsonb" => Type::Json,
        other => {
            return Err(SqlError::new(
                "42704",
                format!("type \"{other}\" does not exist"),
                t.pos.0,
            ));
        }
    })
}

impl Table {
    /// Checks a `CREATE TABLE` and makes the table it describes.
    pub fn new(c: &CreateTable) -> Result<Table, SqlError> {
        let name = c.name.name.clone();
        let mut columns: Vec<Column> = Vec::new();
        let mut key: Option<Vec<usize>> = None;
        let twice = |at: Pos| {
            SqlError::new(
                "42P16",
                format!(
                    "multiple primary keys for table \"{name}\" are not allowed"
                ),
                at.0,
            )
        };
        for d in &c.columns {
            if columns.iter().any(|x| x.name == d.name.name) {
                return Err(SqlError::new(
                    "42701",
                    format!(
                        "column \"{}\" specified more than once",
                        d.name.name
                    ),
                    d.name.pos.0,
                ));
            }
            if d.primary_key {
                if key.is_some() {
                    return Err(twice(d.name.pos));
                }
                key = Some(vec![columns.len()]);
            }
            columns.push(Column {
                name: d.name.name.clone(),
                ty: sql_type(&d.ty)?,
                not_null: d.not_null,
            });
        }
        if let Some(k) = &c.key {
            let at = k.first().map_or(c.name.pos, |i| i.pos);
            if key.is_some() {
                return Err(twice(at));
            }
            let mut idx = Vec::new();
            for i in k {
                let n = columns
                    .iter()
                    .position(|x| x.name == i.name)
                    .ok_or_else(|| {
                        SqlError::new(
                            "42703",
                            format!(
                                "column \"{}\" named in key does not exist",
                                i.name
                            ),
                            i.pos.0,
                        )
                    })?;
                if idx.contains(&n) {
                    return Err(SqlError::new(
                        "42701",
                        format!(
                            "column \"{}\" appears twice in primary key \
                             constraint",
                            i.name
                        ),
                        i.pos.0,
                    ));
                }
                idx.push(n);
            }
            key = Some(idx);
        }
        // Rows live in key order (spec 5.2). Chapter 22: a table without
        // a primary key gets a hidden one, `rowid`.
        let rowid = key.is_none();
        let key = match key {
            Some(k) => k,
            None => {
                if let Some(d) = c.columns.iter().find(|d| d.name.name == ROWID)
                {
                    return Err(SqlError::new(
                        "42701",
                        format!(
                            "column \"{ROWID}\" is the hidden key of a table \
                             without a primary key: declare a primary key"
                        ),
                        d.name.pos.0,
                    ));
                }
                columns.push(Column {
                    name: ROWID.into(),
                    ty: Type::Int,
                    not_null: true,
                });
                vec![columns.len() - 1]
            }
        };
        for &k in &key {
            columns[k].not_null = true;
        }
        let layout = match &c.layout {
            Some(l) => Layout::parse(l)?,
            None => Layout::Auto,
        };
        Ok(Table {
            name,
            columns,
            key,
            virt: Vec::new(),
            layout,
            rowid,
        })
    }

    /// Chapter 22: the columns a user sees, `*` and an INSERT without
    /// a column list: every stored column but a hidden `rowid`.
    pub fn visible(&self) -> usize {
        self.columns.len() - self.rowid as usize
    }

    /// Chapter 22: whether column `c` is the hidden `rowid`.
    pub fn is_rowid(&self, c: usize) -> bool {
        self.rowid && c + 1 == self.columns.len()
    }

    /// Every column, stored and virtual (chapter 16).
    pub fn width(&self) -> usize {
        self.columns.len() + self.virt.len()
    }

    /// Column `c`'s type, stored or virtual.
    pub fn ty(&self, c: usize) -> Type {
        match self.virtual_of(c) {
            Some(v) => v.ty,
            None => self.columns[c].ty,
        }
    }

    /// Column `c`'s name; a virtual column's is its expression.
    pub fn col_name(&self, c: usize) -> String {
        match self.virtual_of(c) {
            Some(v) => v.text(self),
            None => self.columns[c].name.clone(),
        }
    }

    pub fn virtual_of(&self, c: usize) -> Option<&Virtual> {
        c.checked_sub(self.columns.len()).map(|j| &self.virt[j])
    }

    /// The stored column a column's value comes from: itself, or a
    /// virtual column's document.
    pub fn stored_of(&self, c: usize) -> usize {
        self.virtual_of(c).map_or(c, |v| v.doc)
    }

    /// The virtual column for this path of this document column: the
    /// one there is, or a new one.
    pub fn virtual_for(&mut self, v: Virtual) -> usize {
        let j = match self.virt.iter().position(|x| *x == v) {
            Some(j) => j,
            None => {
                self.virt.push(v);
                self.virt.len() - 1
            }
        };
        self.columns.len() + j
    }

    /// A table from the definition the catalog keeps.
    pub fn parse(definition: &str) -> Result<Table, SqlError> {
        match crate::parser::parse(definition)? {
            Stmt::CreateTable(c) => Table::new(&c),
            _ => Err(SqlError::new(
                "XX001",
                format!("not a table definition: {definition}"),
                0,
            )),
        }
    }

    /// The definition as the catalog keeps it: platodb's type names and
    /// the key written last, so every way of writing one table gives the
    /// same text.
    pub fn definition(&self) -> String {
        let id = |n: &str| Ident {
            name: n.to_string(),
            pos: Pos(0),
        };
        let c = CreateTable {
            name: id(&self.name),
            columns: self
                .columns
                .iter()
                .take(self.visible())
                .enumerate()
                .map(|(i, c)| ColumnDef {
                    name: id(&c.name),
                    ty: TypeName {
                        name: c.ty.name().to_string(),
                        pos: Pos(0),
                    },
                    primary_key: false,
                    // Implied for key columns, so not written: the
                    // definitions of chapter 13 read back the same.
                    not_null: c.not_null && !self.key.contains(&i),
                })
                .collect(),
            // Chapter 22: none for a table with a hidden rowid.
            key: (!self.rowid).then(|| {
                self.key
                    .iter()
                    .map(|&k| id(&self.columns[k].name))
                    .collect()
            }),
            // Written only when chosen: the definitions of the chapters
            // before 19 read back the same.
            layout: (self.layout != Layout::Auto)
                .then(|| id(self.layout.name())),
        };
        Stmt::CreateTable(c).to_string()
    }

    /// Where a stored column's value is. A virtual column has no place.
    pub fn place(&self, col: usize) -> Place {
        match self.key.iter().position(|&k| k == col) {
            Some(k) => Place::Key(k as u32),
            None => {
                let v = (0..col).filter(|c| !self.key.contains(c)).count();
                Place::Value(v as u32)
            }
        }
    }

    /// The columns stored in the row, in table order.
    pub fn value_columns(&self) -> Vec<usize> {
        (0..self.columns.len())
            .filter(|c| !self.key.contains(c))
            .collect()
    }

    /// The keyspace's schema (spec 5.4) as the catalog writes it.
    pub fn key_types(&self) -> String {
        let t: Vec<&str> = self
            .key
            .iter()
            .map(|&k| self.columns[k].ty.name())
            .collect();
        t.join(" ")
    }

    pub fn value_types(&self) -> String {
        let t: Vec<&str> = self
            .value_columns()
            .iter()
            .map(|&k| self.columns[k].ty.name())
            .collect();
        t.join(" ")
    }

    /// A stored row's columns in table order, from its key and value
    /// (chapter 15: what ANALYZE reads).
    pub fn decode(&self, k: &[u8], v: &[u8]) -> Result<Vec<Value>, String> {
        let k = key::decode(k).map_err(|e| e.to_string())?;
        let v = row::decode(v).map_err(|e| e.to_string())?;
        (0..self.columns.len())
            .map(|c| match self.place(c) {
                Place::Key(n) => k
                    .get(n as usize)
                    .map(|x| x.0.clone())
                    .ok_or_else(|| "short key".to_string()),
                Place::Value(n) => {
                    Ok(v.get(n as usize).cloned().unwrap_or(Value::Null))
                }
            })
            .collect()
    }

    /// The key and value a row of this table is stored as.
    pub fn encode(&self, r: &[Value]) -> (Vec<u8>, Vec<u8>) {
        let k: Vec<Value> = self.key.iter().map(|&c| r[c].clone()).collect();
        let v: Vec<Value> =
            self.value_columns().iter().map(|&c| r[c].clone()).collect();
        (key::encode(&k), row::encode(&v))
    }
}

impl Virtual {
    /// `JSON_VALUE(doc, '$.city')`, as an index definition writes it:
    /// RETURNING only for a type other than text, the default.
    pub fn text(&self, t: &Table) -> String {
        self.text_in(t, None)
    }

    /// The same, its document qualified in a join: `JSON_VALUE(p.doc, ..)`.
    pub fn text_in(&self, t: &Table, called: Option<&str>) -> String {
        let doc = Ident {
            name: t.columns[self.doc].name.clone(),
            pos: Pos(0),
        };
        let doc = match called {
            Some(q) => format!("{q}.{doc}"),
            None => doc.to_string(),
        };
        let path = format!("'{}'", self.path.replace('\'', "''"));
        match self.ty {
            Type::Text => format!("JSON_VALUE({doc}, {path})"),
            ty => format!("JSON_VALUE({doc}, {path} RETURNING {})", ty.name()),
        }
    }
}
