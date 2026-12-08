//! The parser: tokens in, a tree out. Statements are parsed by
//! **recursive descent**: one function per piece of the grammar
//! (`select`, `insert`, `create_table`), each reading the tokens it
//! expects and calling the function for each piece inside it.
//!
//! Expressions are parsed by **Pratt parsing** (Vaughan Pratt, "Top Down
//! Operator Precedence", 1973): one loop that reads an operand, then,
//! while the next operator binds at least as tightly as the caller
//! allows, reads that operator and its right operand. Each operator has
//! a **binding power** (`ast::bp`), so `1 + 2 * 3` groups the `2 * 3`
//! first because `*` binds more tightly than `+`.

use crate::SqlError;
use crate::ast::*;
use crate::lexer::{Tok, Token, tokens};

pub struct Parser {
    toks: Vec<Token>,
    i: usize,
    /// The highest parameter number seen, for numbering `?`.
    params: u32,
}

/// Parses one statement, with an optional `;` after it.
pub fn parse(src: &str) -> Result<Stmt, SqlError> {
    let mut p = Parser {
        toks: tokens(src)?,
        i: 0,
        params: 0,
    };
    let s = p.statement()?;
    p.eat_sym(";");
    if p.peek() != &Tok::End {
        return Err(p.unexpected());
    }
    Ok(s)
}

/// The statements of a script, split at the `;` that are tokens (not
/// those inside strings or comments), each with its byte offset.
pub fn split(src: &str) -> Result<Vec<(usize, &str)>, SqlError> {
    let mut out = Vec::new();
    let mut start = None;
    for t in tokens(src)? {
        match t.tok {
            Tok::Sym(";") | Tok::End => {
                if let Some(s) = start.take() {
                    out.push((s, src[s..t.pos].trim_end()));
                }
            }
            _ => {
                start.get_or_insert(t.pos);
            }
        }
    }
    Ok(out)
}

impl Parser {
    fn peek(&self) -> &Tok {
        &self.toks[self.i].tok
    }

    fn pos(&self) -> Pos {
        Pos(self.toks[self.i].pos)
    }

    fn next(&mut self) -> Token {
        let t = self.toks[self.i].clone();
        if self.i + 1 < self.toks.len() {
            self.i += 1;
        }
        t
    }

    /// PostgreSQL's message for a token the grammar did not expect.
    fn unexpected(&self) -> SqlError {
        let t = &self.toks[self.i];
        match t.tok {
            Tok::End => {
                SqlError::new("42601", "syntax error at end of input", t.pos)
            }
            _ => SqlError::new(
                "42601",
                format!("syntax error at or near \"{}\"", t.text),
                t.pos,
            ),
        }
    }

    fn is_word(&self, w: &str) -> bool {
        matches!(self.peek(), Tok::Word(x) if x == w)
    }

    fn eat_word(&mut self, w: &str) -> bool {
        let yes = self.is_word(w);
        if yes {
            self.next();
        }
        yes
    }

    fn word(&mut self, w: &str) -> Result<(), SqlError> {
        if self.eat_word(w) {
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    fn eat_sym(&mut self, s: &str) -> bool {
        let yes = matches!(self.peek(), Tok::Sym(x) if *x == s);
        if yes {
            self.next();
        }
        yes
    }

    fn sym(&mut self, s: &str) -> Result<(), SqlError> {
        if self.eat_sym(s) {
            Ok(())
        } else {
            Err(self.unexpected())
        }
    }

    /// A name: an unreserved word, or anything "quoted".
    fn ident(&mut self) -> Result<Ident, SqlError> {
        let pos = self.pos();
        match self.peek().clone() {
            Tok::Word(w) if !RESERVED.contains(&w.as_str()) => {
                self.next();
                Ok(Ident { name: w, pos })
            }
            Tok::Quoted(q) => {
                self.next();
                Ok(Ident { name: q, pos })
            }
            _ => Err(self.unexpected()),
        }
    }

    fn list<T>(
        &mut self,
        mut one: impl FnMut(&mut Self) -> Result<T, SqlError>,
    ) -> Result<Vec<T>, SqlError> {
        let mut v = vec![one(self)?];
        while self.eat_sym(",") {
            v.push(one(self)?);
        }
        Ok(v)
    }

    fn statement(&mut self) -> Result<Stmt, SqlError> {
        if self.eat_word("explain") {
            // Chapter 15: SQLite's EXPLAIN QUERY PLAN and PostgreSQL's
            // EXPLAIN ANALYZE print the plan; plain EXPLAIN, the program.
            if self.eat_word("query") {
                self.word("plan")?;
                let s = self.statement()?;
                return Ok(Stmt::ExplainPlan(Box::new(s), false));
            }
            // EXPLAIN ANALYZE t is the plain EXPLAIN of `ANALYZE t`;
            // EXPLAIN ANALYZE SELECT ... runs the SELECT.
            if self.is_word("analyze") && self.next_starts_statement() {
                self.next();
                let s = self.statement()?;
                return Ok(Stmt::ExplainPlan(Box::new(s), true));
            }
            return Ok(Stmt::Explain(Box::new(self.statement()?)));
        }
        if self.eat_word("analyze") {
            let t = match self.peek() {
                Tok::Word(_) | Tok::Quoted(_) => Some(self.ident()?),
                _ => None,
            };
            return Ok(Stmt::Analyze(t));
        }
        match self.peek() {
            Tok::Word(w) if w == "select" => self.select().map(Stmt::Select),
            Tok::Word(w) if w == "insert" => self.insert().map(Stmt::Insert),
            Tok::Word(w) if w == "create" => {
                let next = self.toks.get(self.i + 1).map(|t| &t.tok);
                match next {
                    Some(Tok::Word(w)) if w == "index" || w == "unique" => {
                        self.create_index().map(Stmt::CreateIndex)
                    }
                    // Chapter 16: a table of documents.
                    Some(Tok::Word(w)) if w == "collection" => {
                        self.next();
                        self.next();
                        Ok(Stmt::CreateCollection(self.ident()?))
                    }
                    // Chapter 17: a property graph over tables.
                    Some(Tok::Word(w)) if w == "property" || w == "graph" => {
                        self.create_graph().map(Stmt::CreateGraph)
                    }
                    _ => self.create_table().map(Stmt::CreateTable),
                }
            }
            Tok::Word(w) if w == "update" => self.update().map(Stmt::Update),
            Tok::Word(w) if w == "delete" => self.delete().map(Stmt::Delete),
            // Chapter 19: PostgreSQL's ALTER TABLE ... SET (option).
            Tok::Word(w) if w == "alter" => {
                self.next();
                self.word("table")?;
                let t = self.ident()?;
                // Chapter 22: pgbench's `ALTER TABLE t ADD PRIMARY KEY (c)`.
                if self.eat_word("add") {
                    self.word("primary")?;
                    self.word("key")?;
                    self.sym("(")?;
                    let cs = self.list(Self::ident)?;
                    self.sym(")")?;
                    return Ok(Stmt::AddPrimaryKey(t, cs));
                }
                self.word("set")?;
                self.sym("(")?;
                self.word("layout")?;
                self.sym("=")?;
                let l = self.ident()?;
                self.sym(")")?;
                Ok(Stmt::SetLayout(t, l))
            }
            Tok::Word(w) if w == "drop" => {
                self.next();
                if self.is_word("property") || self.is_word("graph") {
                    if self.eat_word("property") {
                        self.word("graph")?;
                    } else {
                        self.next();
                    }
                    return Ok(Stmt::DropGraph(self.ident()?));
                }
                let index = self.eat_word("index");
                if !index {
                    self.word("table")?;
                }
                // Chapter 22: `IF EXISTS` and several names (pgbench).
                let if_exists = self.is_word("if") && {
                    self.next();
                    self.word("exists")?;
                    true
                };
                let names = self.list(Self::ident)?;
                Ok(Stmt::Drop(names, index, if_exists))
            }
            // Chapter 22: TRUNCATE, and the transaction block's three
            // statements, in PostgreSQL's spellings.
            Tok::Word(w) if w == "truncate" => {
                self.next();
                self.eat_word("table");
                Ok(Stmt::Truncate(self.list(Self::ident)?))
            }
            Tok::Word(w) if w == "begin" || w == "start" => {
                if self.eat_word("start") {
                    self.word("transaction")?;
                } else {
                    self.next();
                    let _ =
                        self.eat_word("transaction") || self.eat_word("work");
                }
                self.isolation()?;
                Ok(Stmt::Txn(TxnStmt::Begin))
            }
            Tok::Word(w) if w == "commit" || w == "end" => {
                self.next();
                let _ = self.eat_word("transaction") || self.eat_word("work");
                Ok(Stmt::Txn(TxnStmt::Commit))
            }
            Tok::Word(w) if w == "rollback" || w == "abort" => {
                self.next();
                let _ = self.eat_word("transaction") || self.eat_word("work");
                Ok(Stmt::Txn(TxnStmt::Rollback))
            }
            _ => Err(self.unexpected()),
        }
    }

    /// `CREATE TABLE name (col type [PRIMARY KEY], ... [, PRIMARY KEY
    /// (col, ...)])`
    fn create_table(&mut self) -> Result<CreateTable, SqlError> {
        self.word("create")?;
        self.word("table")?;
        let name = self.ident()?;
        self.sym("(")?;
        let (mut columns, mut key) = (Vec::new(), None);
        loop {
            if self.is_word("primary") && key.is_none() {
                self.next();
                self.word("key")?;
                self.sym("(")?;
                key = Some(self.list(Self::ident)?);
                self.sym(")")?;
            } else {
                let name = self.ident()?;
                let ty = self.type_name()?;
                // Constraints, in any order: NOT NULL, PRIMARY KEY.
                let (mut primary_key, mut not_null) = (false, false);
                loop {
                    if !primary_key && self.eat_word("primary") {
                        self.word("key")?;
                        primary_key = true;
                    } else if !not_null && self.is_word("not") {
                        self.next();
                        self.word("null")?;
                        not_null = true;
                    } else {
                        break;
                    }
                }
                columns.push(ColumnDef {
                    name,
                    ty,
                    primary_key,
                    not_null,
                });
            }
            if !self.eat_sym(",") {
                break;
            }
        }
        self.sym(")")?;
        // Chapter 19: PostgreSQL's place for a table's options.
        // Chapter 22: and `fillfactor`, which pgbench writes. platodb
        // accepts it and keeps nothing of it: a B+tree page splits when
        // it is full, whatever the factor.
        let mut layout = None;
        if self.eat_word("with") {
            self.sym("(")?;
            loop {
                if self.eat_word("fillfactor") {
                    self.sym("=")?;
                    match self.peek() {
                        Tok::Number(n)
                            if n.bytes().all(|b| b.is_ascii_digit()) =>
                        {
                            self.next();
                        }
                        _ => return Err(self.unexpected()),
                    }
                } else {
                    self.word("layout")?;
                    self.sym("=")?;
                    layout = Some(self.ident()?);
                }
                if !self.eat_sym(",") {
                    break;
                }
            }
            self.sym(")")?;
        }
        Ok(CreateTable {
            name,
            columns,
            key,
            layout,
        })
    }

    /// `CREATE [UNIQUE] INDEX name ON table (col [ASC|DESC], ...)`
    fn create_index(&mut self) -> Result<CreateIndex, SqlError> {
        self.word("create")?;
        let unique = self.eat_word("unique");
        self.word("index")?;
        let name = self.ident()?;
        self.word("on")?;
        let table = self.ident()?;
        self.sym("(")?;
        // A column, or (chapter 16) an expression: the binder decides
        // which expressions an index may hold.
        let columns = self.list(|p| {
            let c = p.expr(0)?;
            let desc = p.eat_word("desc");
            if !desc {
                p.eat_word("asc");
            }
            Ok((c, desc))
        })?;
        self.sym(")")?;
        Ok(CreateIndex {
            name,
            table,
            unique,
            columns,
        })
    }

    /// `UPDATE t SET col = e, ... [WHERE e]`
    fn update(&mut self) -> Result<Update, SqlError> {
        self.word("update")?;
        let table = self.ident()?;
        self.word("set")?;
        let set = self.list(|p| {
            let c = p.ident()?;
            p.sym("=")?;
            Ok((c, p.expr(0)?))
        })?;
        let filter = self.filter()?;
        Ok(Update { table, set, filter })
    }

    /// `DELETE FROM t [WHERE e]`
    fn delete(&mut self) -> Result<Delete, SqlError> {
        self.word("delete")?;
        self.word("from")?;
        let table = self.ident()?;
        let filter = self.filter()?;
        Ok(Delete { table, filter })
    }

    fn filter(&mut self) -> Result<Option<Expr>, SqlError> {
        Ok(if self.eat_word("where") {
            Some(self.expr(0)?)
        } else {
            None
        })
    }

    /// A type name: one word, or `double precision`.
    fn type_name(&mut self) -> Result<TypeName, SqlError> {
        let pos = self.pos();
        let Tok::Word(w) = self.peek().clone() else {
            return Err(self.unexpected());
        };
        self.next();
        let name = if w == "double" && self.eat_word("precision") {
            "double precision".to_string()
        } else {
            w
        };
        // Chapter 22: `char(n)`, `character(n)`, `character varying(n)`,
        // as pgbench declares its filler columns: text, like varchar.
        let name = match name.as_str() {
            "character" if self.eat_word("varying") => "varchar".to_string(),
            "char" | "character" | "bpchar" => "char".to_string(),
            _ => name,
        };
        // Chapter 15: `varchar(40)`, as sqllogictest's tables declare
        // their text. platodb keeps the type, text, and not the length,
        // which it does not check (spec 13.1).
        if (name == "varchar" || name == "char") && self.eat_sym("(") {
            match self.peek() {
                Tok::Number(n) if n.bytes().all(|b| b.is_ascii_digit()) => {
                    self.next();
                }
                _ => return Err(self.unexpected()),
            }
            self.sym(")")?;
        }
        Ok(TypeName { name, pos })
    }

    /// `INSERT INTO t [(col, ...)] VALUES (e, ...), ...`
    fn insert(&mut self) -> Result<Insert, SqlError> {
        self.word("insert")?;
        self.word("into")?;
        let table = self.ident()?;
        let columns = if self.eat_sym("(") {
            let c = self.list(Self::ident)?;
            self.sym(")")?;
            c
        } else {
            Vec::new()
        };
        if self.is_word("select") {
            let q = self.select()?;
            return Ok(Insert {
                table,
                columns,
                rows: Vec::new(),
                query: Some(Box::new(q)),
            });
        }
        self.word("values")?;
        let rows = self.list(|p| {
            p.sym("(")?;
            let r = p.list(|p| p.expr(0))?;
            p.sym(")")?;
            Ok(r)
        })?;
        Ok(Insert {
            table,
            columns,
            rows,
            query: None,
        })
    }

    /// `SELECT item, ... [FROM t [[AS] alias] {, t | [INNER] JOIN t ON e
    /// | CROSS JOIN t}] [WHERE e]`
    fn select(&mut self) -> Result<Select, SqlError> {
        self.word("select")?;
        // Chapter 24: ALL is the default; DISTINCT is not supported.
        self.eat_word("all");
        let items = self.list(Self::item)?;
        let mut from = Vec::new();
        if self.eat_word("from") {
            let table = self.table_ref()?;
            from.push(FromItem {
                table,
                join: Join::First,
            });
            loop {
                let join = if self.eat_sym(",") {
                    Join::Comma
                } else if self.eat_word("cross") {
                    self.word("join")?;
                    Join::Cross
                } else if self.is_word("join") || self.is_word("inner") {
                    self.eat_word("inner");
                    self.word("join")?;
                    // The ON condition is read after the table.
                    Join::On(Expr {
                        kind: Kind::Null,
                        pos: self.pos(),
                    })
                } else {
                    for w in ["left", "right", "full", "natural"] {
                        if self.is_word(w) {
                            let msg = format!(
                                "{} JOIN is not supported in platodb",
                                w.to_uppercase()
                            );
                            return Err(SqlError::new(
                                "0A000",
                                msg,
                                self.pos().0,
                            ));
                        }
                    }
                    break;
                };
                let table = self.table_ref()?;
                let join = match join {
                    Join::On(_) => {
                        if self.is_word("using") {
                            return Err(SqlError::new(
                                "0A000",
                                "JOIN ... USING is not supported in platodb",
                                self.pos().0,
                            ));
                        }
                        self.word("on")?;
                        Join::On(self.expr(0)?)
                    }
                    j => j,
                };
                from.push(FromItem { table, join });
            }
        }
        let filter = self.filter()?;
        let mut group = Vec::new();
        if self.eat_word("group") {
            self.word("by")?;
            group = self.list(|p| p.expr(0))?;
        }
        let having = if self.eat_word("having") {
            Some(self.expr(0)?)
        } else {
            None
        };
        let mut order = Vec::new();
        if self.eat_word("order") {
            self.word("by")?;
            order = self.list(|p| {
                let expr = p.expr(0)?;
                let desc = p.eat_word("desc");
                if !desc {
                    p.eat_word("asc");
                }
                let mut nulls_first = None;
                if p.eat_word("nulls") {
                    nulls_first = Some(p.eat_word("first"));
                    if nulls_first == Some(false) {
                        p.word("last")?;
                    }
                }
                Ok(OrderTerm {
                    expr,
                    desc,
                    nulls_first,
                })
            })?;
        }
        let limit = if self.eat_word("limit") {
            Some(self.expr(0)?)
        } else {
            None
        };
        let offset = if self.eat_word("offset") {
            Some(self.expr(0)?)
        } else {
            None
        };
        Ok(Select {
            items,
            from,
            filter,
            group,
            having,
            order,
            limit,
            offset,
        })
    }

    fn table_ref(&mut self) -> Result<TableRef, SqlError> {
        let at_call = matches!(
            self.toks.get(self.i + 1).map(|t| &t.tok),
            Some(Tok::Sym("("))
        );
        if self.is_word("graph_table") && at_call {
            let pos = self.pos();
            self.next();
            let g = self.graph_table()?;
            let alias = self.alias()?;
            return Ok(TableRef {
                name: Ident {
                    name: "graph_table".into(),
                    pos,
                },
                alias,
                json: None,
                graph: Some(Box::new(g)),
                series: None,
            });
        }
        if self.is_word("json_table") && at_call {
            let pos = self.pos();
            self.next();
            let j = self.json_table()?;
            let alias = self.alias()?;
            return Ok(TableRef {
                name: Ident {
                    name: "json_table".into(),
                    pos,
                },
                alias,
                json: Some(Box::new(j)),
                graph: None,
                series: None,
            });
        }
        // Chapter 22: pgbench's `generate_series(1, n) AS aid`, whose one
        // column is named by the alias, as in PostgreSQL.
        if self.is_word("generate_series") && at_call {
            let pos = self.pos();
            self.next();
            self.sym("(")?;
            let start = self.expr(0)?;
            self.sym(",")?;
            let stop = self.expr(0)?;
            self.sym(")")?;
            let alias = self.alias()?;
            return Ok(TableRef {
                name: Ident {
                    name: "generate_series".into(),
                    pos,
                },
                alias,
                json: None,
                graph: None,
                series: Some(Box::new((start, stop))),
            });
        }
        let name = self.ident()?;
        let alias = self.alias()?;
        Ok(TableRef {
            name,
            alias,
            json: None,
            graph: None,
            series: None,
        })
    }

    /// Chapter 22: `ISOLATION LEVEL ...` after BEGIN, read and accepted:
    /// platodb runs every transaction at one level (spec 12.3), and the
    /// standard lets a database give a stronger level than asked for.
    fn isolation(&mut self) -> Result<(), SqlError> {
        if !self.eat_word("isolation") {
            return Ok(());
        }
        self.word("level")?;
        if self.eat_word("serializable") {
            return Ok(());
        }
        if self.eat_word("repeatable") {
            return self.word("read");
        }
        self.word("read")?;
        if !self.eat_word("committed") {
            self.word("uncommitted")?;
        }
        Ok(())
    }

    /// Chapter 17. `CREATE PROPERTY GRAPH ...` or `CREATE GRAPH ...`.
    fn create_graph(&mut self) -> Result<CreateGraph, SqlError> {
        self.word("create")?;
        if !self.eat_word("property") {
            self.word("graph")?;
            let name = self.ident()?;
            let edges = self.list(|p| {
                p.word("edge")?;
                let e = p.ident()?;
                p.word("from")?;
                let v = p.ident()?;
                p.word("to")?;
                Ok((e, v, p.ident()?))
            })?;
            return Ok(CreateGraph {
                name,
                form: GraphForm::Short(edges),
            });
        }
        self.word("graph")?;
        let name = self.ident()?;
        let key = |p: &mut Self| -> Result<Option<Vec<Ident>>, SqlError> {
            if !p.eat_word("key") {
                return Ok(None);
            }
            p.sym("(")?;
            let k = p.list(Self::ident)?;
            p.sym(")")?;
            Ok(Some(k))
        };
        self.word("vertex")?;
        self.word("tables")?;
        self.sym("(")?;
        let vertices = self.list(|p| {
            let table = p.ident()?;
            Ok(VertexTable {
                table,
                key: key(p)?,
            })
        })?;
        self.sym(")")?;
        let end = |p: &mut Self, w: &str| {
            p.word(w)?;
            p.word("key")?;
            p.sym("(")?;
            let c = p.list(Self::ident)?;
            p.sym(")")?;
            p.word("references")?;
            let t = p.ident()?;
            p.sym("(")?;
            let k = p.list(Self::ident)?;
            p.sym(")")?;
            Ok((c, t, k))
        };
        self.word("edge")?;
        self.word("tables")?;
        self.sym("(")?;
        let edges = self.list(|p| {
            let table = p.ident()?;
            let key = key(p)?;
            let source = end(p, "source")?;
            let destination = end(p, "destination")?;
            Ok(EdgeTable {
                table,
                key,
                source,
                destination,
            })
        })?;
        self.sym(")")?;
        Ok(CreateGraph {
            name,
            form: GraphForm::Full { vertices, edges },
        })
    }

    /// Chapter 17. `(g MATCH path [WHERE e] COLUMNS (e [AS n], ...))`,
    /// after GRAPH_TABLE.
    fn graph_table(&mut self) -> Result<GraphTable, SqlError> {
        self.sym("(")?;
        let graph = self.ident()?;
        self.word("match")?;
        let mut path = vec![self.vertex()?];
        while let Some(e) = self.edge()? {
            path.push(e);
            path.push(self.vertex()?);
        }
        if matches!(self.peek(), Tok::Sym(",")) {
            return Err(self.not_supported("more than one path pattern"));
        }
        let filter = self.filter()?;
        self.word("columns")?;
        self.sym("(")?;
        let columns = self.list(|p| {
            let e = p.expr(0)?;
            let a = if p.eat_word("as") {
                Some(p.ident()?)
            } else {
                None
            };
            Ok((e, a))
        })?;
        self.sym(")")?;
        self.sym(")")?;
        Ok(GraphTable {
            graph,
            path,
            filter,
            columns,
        })
    }

    /// What is inside `( )` or `[ ]`: `[var] [IS label] [WHERE e]`.
    fn pattern(&mut self) -> Result<Pattern, SqlError> {
        let var = match self.peek() {
            Tok::Word(w) if w == "is" || w == "where" => None,
            Tok::Word(_) | Tok::Quoted(_) => Some(self.ident()?),
            _ => None,
        };
        let label = if self.eat_word("is") {
            Some(self.ident()?)
        } else {
            None
        };
        Ok(Pattern {
            var,
            label,
            filter: self.filter()?,
        })
    }

    /// `( pattern )`.
    fn vertex(&mut self) -> Result<Element, SqlError> {
        self.sym("(")?;
        if matches!(self.peek(), Tok::Sym("(")) {
            return Err(self.not_supported("a parenthesized path pattern"));
        }
        let p = self.pattern()?;
        self.sym(")")?;
        Ok(Element::Vertex(p))
    }

    /// An edge, if one comes next: `-[ p ]->`, `<-[ p ]-`, `->`, `<-`,
    /// then an optional quantifier `{n}`, `{n,m}` or `{,m}`. An edge in
    /// either direction (`-[ ]-`, `-`) is not supported.
    fn edge(&mut self) -> Result<Option<Element>, SqlError> {
        let right = match self.peek() {
            Tok::Sym("-") => true,
            Tok::Sym("<") => {
                self.next();
                false
            }
            _ => return Ok(None),
        };
        self.sym("-")?;
        let p = if self.eat_sym("[") {
            let p = self.pattern()?;
            self.sym("]")?;
            self.sym("-")?;
            p
        } else {
            Pattern {
                var: None,
                label: None,
                filter: None,
            }
        };
        if right && !self.eat_sym(">") {
            return Err(
                self.not_supported("an edge pattern of either direction")
            );
        }
        let q = if self.eat_sym("{") {
            let lo = if matches!(self.peek(), Tok::Sym(",")) {
                0
            } else {
                self.count()?
            };
            let hi = if self.eat_sym(",") {
                if matches!(self.peek(), Tok::Sym("}")) {
                    return Err(
                        self.not_supported("a quantifier with no upper bound")
                    );
                }
                self.count()?
            } else {
                lo
            };
            if lo > hi {
                return Err(SqlError::new(
                    "42601",
                    format!(
                        "a quantifier's lower bound {lo} is above its upper \
                         bound {hi}"
                    ),
                    self.pos().0,
                ));
            }
            self.sym("}")?;
            Some((lo, hi))
        } else if matches!(self.peek(), Tok::Sym("*") | Tok::Sym("+")) {
            return Err(self.not_supported("a quantifier with no upper bound"));
        } else {
            None
        };
        Ok(Some(Element::Edge(p, right, q)))
    }

    /// A small whole number, for a quantifier.
    fn count(&mut self) -> Result<u32, SqlError> {
        match self.peek().clone() {
            Tok::Number(n) => match n.parse::<u32>() {
                Ok(v) => {
                    self.next();
                    Ok(v)
                }
                Err(_) => Err(self.unexpected()),
            },
            _ => Err(self.unexpected()),
        }
    }

    /// A string literal, where SQL/JSON wants a path.
    fn path_str(&mut self) -> Result<Str, SqlError> {
        let pos = self.pos();
        match self.peek().clone() {
            Tok::Str(text) => {
                self.next();
                Ok(Str { text, pos })
            }
            _ => Err(SqlError::new(
                "0A000",
                "platodb takes a JSON path as a string literal",
                pos.0,
            )),
        }
    }

    fn not_supported(&self, what: &str) -> SqlError {
        SqlError::new(
            "0A000",
            format!("{what} is not supported in platodb"),
            self.pos().0,
        )
    }

    /// Chapter 16. `(doc, 'path' COLUMNS (col, ...))`, after JSON_TABLE.
    fn json_table(&mut self) -> Result<JsonTable, SqlError> {
        self.sym("(")?;
        let doc = self.expr(0)?;
        self.sym(",")?;
        let path = self.path_str()?;
        if self.is_word("as") || self.is_word("passing") {
            return Err(self.not_supported("JSON_TABLE's AS and PASSING"));
        }
        self.word("columns")?;
        self.sym("(")?;
        let columns = self.list(|p| {
            if p.is_word("nested") {
                return Err(p.not_supported("NESTED PATH"));
            }
            let name = p.ident()?;
            if p.eat_word("for") {
                p.word("ordinality")?;
                return Ok(JtColumn {
                    name,
                    kind: JtKind::Ordinality,
                });
            }
            let ty = p.type_name()?;
            let exists = p.eat_word("exists");
            let path = if p.eat_word("path") {
                Some(p.path_str()?)
            } else {
                None
            };
            let kind = if exists {
                JtKind::Exists(ty, path)
            } else {
                JtKind::Value(ty, path)
            };
            Ok(JtColumn { name, kind })
        })?;
        self.sym(")")?;
        if self.is_word("error") || self.is_word("empty") {
            return Err(self.not_supported("JSON_TABLE's ON ERROR"));
        }
        self.sym(")")?;
        Ok(JsonTable { doc, path, columns })
    }

    /// Chapter 16. The arguments of JSON_VALUE, JSON_QUERY and
    /// JSON_EXISTS, after the name: `(doc, 'path' [RETURNING t]
    /// [wrapper] [b ON EMPTY] [b ON ERROR])`.
    fn json_call(&mut self, func: JsonFunc) -> Result<JsonCall, SqlError> {
        self.sym("(")?;
        let doc = self.expr(0)?;
        self.sym(",")?;
        let path = self.path_str()?;
        if self.is_word("passing") {
            return Err(self.not_supported("PASSING"));
        }
        let returning = if self.eat_word("returning") {
            Some(self.type_name()?)
        } else {
            None
        };
        let mut wrapper = Wrapper::Without;
        if func == JsonFunc::Query {
            if self.eat_word("without") {
                self.eat_word("array");
                self.word("wrapper")?;
            } else if self.eat_word("with") {
                wrapper = if self.eat_word("conditional") {
                    Wrapper::Conditional
                } else {
                    self.eat_word("unconditional");
                    Wrapper::Unconditional
                };
                self.eat_word("array");
                self.word("wrapper")?;
            }
            if self.is_word("keep") || self.is_word("omit") {
                return Err(self.not_supported("KEEP QUOTES and OMIT QUOTES"));
            }
        }
        let mut on_empty = None;
        let mut on_error = None;
        while !self.eat_sym(")") {
            let b = self.behavior()?;
            self.word("on")?;
            if on_error.is_none()
                && on_empty.is_none()
                && self.eat_word("empty")
            {
                on_empty = Some(b);
            } else if on_error.is_none() && self.eat_word("error") {
                on_error = Some(b);
            } else {
                return Err(self.unexpected());
            }
        }
        Ok(JsonCall {
            func,
            doc,
            path,
            returning,
            wrapper,
            on_empty,
            on_error,
        })
    }

    fn behavior(&mut self) -> Result<Behavior, SqlError> {
        let b = match self.peek() {
            Tok::Word(w) => match w.as_str() {
                "null" => Behavior::Null,
                "error" => Behavior::Error,
                "true" => Behavior::True,
                "false" => Behavior::False,
                "unknown" => Behavior::Unknown,
                "empty" => {
                    self.next();
                    let b = if self.eat_word("object") {
                        Behavior::EmptyObject
                    } else {
                        self.eat_word("array");
                        Behavior::EmptyArray
                    };
                    return Ok(b);
                }
                "default" => {
                    self.next();
                    return Ok(Behavior::Default(Box::new(self.expr(0)?)));
                }
                _ => return Err(self.unexpected()),
            },
            _ => return Err(self.unexpected()),
        };
        self.next();
        Ok(b)
    }

    /// True if the token after the current one starts a statement.
    fn next_starts_statement(&self) -> bool {
        const FIRST: [&str; 9] = [
            "select", "insert", "update", "delete", "create", "drop",
            "explain", "analyze", "alter",
        ];
        matches!(
            self.toks.get(self.i + 1).map(|t| &t.tok),
            Some(Tok::Word(w)) if FIRST.contains(&w.as_str())
        )
    }

    fn item(&mut self) -> Result<Item, SqlError> {
        let pos = self.pos();
        if self.eat_sym("*") {
            return Ok(Item::Star(pos));
        }
        let expr = self.expr(0)?;
        let alias = self.alias()?;
        Ok(Item::Expr { expr, alias })
    }

    /// `AS name`, or a name alone, as PostgreSQL allows: so in `SELECT
    /// name FORM users` the word `FORM` is an alias, and the error is at
    /// `users`.
    fn alias(&mut self) -> Result<Option<Ident>, SqlError> {
        if self.eat_word("as") {
            return self.ident().map(Some);
        }
        match self.peek() {
            Tok::Word(w) if !RESERVED.contains(&w.as_str()) => {
                self.ident().map(Some)
            }
            Tok::Quoted(_) => self.ident().map(Some),
            _ => Ok(None),
        }
    }

    /// Pratt's loop: an operand, then operators while they bind at least
    /// as tightly as `min`.
    pub fn expr(&mut self, min: u8) -> Result<Expr, SqlError> {
        let mut lhs = self.prefix()?;
        // The last operator taken at this level was a comparison: one
        // more would make a chain, which SQL does not allow.
        let mut compared = false;
        loop {
            let pos = self.pos();
            let op = match self.peek() {
                Tok::Word(w) if w == "or" => Some(BinOp::Or),
                Tok::Word(w) if w == "and" => Some(BinOp::And),
                Tok::Sym("=") => Some(BinOp::Eq),
                Tok::Sym("<>" | "!=") => Some(BinOp::Ne),
                Tok::Sym("<") => Some(BinOp::Lt),
                Tok::Sym("<=") => Some(BinOp::Le),
                Tok::Sym(">") => Some(BinOp::Gt),
                Tok::Sym(">=") => Some(BinOp::Ge),
                Tok::Sym("+") => Some(BinOp::Add),
                Tok::Sym("-") => Some(BinOp::Sub),
                Tok::Sym("*") => Some(BinOp::Mul),
                Tok::Sym("/") => Some(BinOp::Div),
                Tok::Sym("%") => Some(BinOp::Rem),
                Tok::Sym("||") => Some(BinOp::Concat),
                _ => None,
            };
            if let Some(op) = op {
                let (l, r) = binding(op);
                if l < min {
                    break;
                }
                if op.is_comparison() && compared {
                    return Err(self.unexpected());
                }
                self.next();
                let rhs = self.expr(r)?;
                compared = op.is_comparison();
                lhs = Expr {
                    kind: Kind::Binary(op, Box::new(lhs), Box::new(rhs)),
                    pos,
                };
                continue;
            }
            // `[NOT] BETWEEN`, `[NOT] IN`, `[NOT] LIKE` (chapter 14).
            let not_next = self.is_word("not")
                && matches!(
                    self.toks.get(self.i + 1).map(|t| &t.tok),
                    Some(Tok::Word(w)) if w == "between" || w == "in"
                        || w == "like"
                );
            if self.is_word("between")
                || self.is_word("in")
                || self.is_word("like")
                || not_next
            {
                if bp::RANGE.0 < min || compared {
                    break;
                }
                let not = self.eat_word("not");
                let kind = if self.eat_word("between") {
                    let lo = self.expr(bp::ADD.0)?;
                    self.word("and")?;
                    let hi = self.expr(bp::ADD.0)?;
                    Kind::Between(
                        Box::new(lhs),
                        Box::new(lo),
                        Box::new(hi),
                        not,
                    )
                } else if self.eat_word("in") {
                    self.sym("(")?;
                    if self.is_word("select") {
                        return Err(SqlError::new(
                            "0A000",
                            "subqueries are not supported in platodb",
                            self.pos().0,
                        ));
                    }
                    let list = self.list(|p| p.expr(0))?;
                    self.sym(")")?;
                    Kind::In(Box::new(lhs), list, not)
                } else {
                    self.word("like")?;
                    let p = self.expr(bp::RANGE.1)?;
                    Kind::Like(Box::new(lhs), Box::new(p), not)
                };
                lhs = Expr { kind, pos };
                compared = true;
                continue;
            }
            if self.is_word("is") {
                if bp::IS.0 < min {
                    break;
                }
                self.next();
                let not = self.eat_word("not");
                let kind = if self.eat_word("null") {
                    Kind::IsNull(Box::new(lhs), not)
                } else if self.eat_word("distinct") {
                    self.word("from")?;
                    let rhs = self.expr(bp::IS.1)?;
                    Kind::IsDistinct(Box::new(lhs), Box::new(rhs), not)
                } else {
                    return Err(self.unexpected());
                };
                lhs = Expr { kind, pos };
                compared = false;
                continue;
            }
            if self.peek() == &Tok::Sym("::") {
                if bp::CAST < min {
                    break;
                }
                self.next();
                let ty = self.type_name()?;
                lhs = Expr {
                    kind: Kind::Cast(Box::new(lhs), ty, true),
                    pos,
                };
                compared = false;
                continue;
            }
            break;
        }
        Ok(lhs)
    }

    /// An operand: a literal, a name, a parameter, a call, a cast, an
    /// expression in parentheses, or a prefix operator and its operand.
    fn prefix(&mut self) -> Result<Expr, SqlError> {
        let pos = self.pos();
        let at = |kind| Expr { kind, pos };
        let back = self.i;
        let t = self.next();
        Ok(match t.tok {
            Tok::Number(n) => at(number(&n, false, t.pos)?),
            Tok::Str(s) => at(Kind::Str(s)),
            Tok::Bytes(b) => at(Kind::Bytes(b)),
            Tok::Param(n) => {
                let n = n.unwrap_or(self.params + 1);
                self.params = self.params.max(n);
                at(Kind::Param(n))
            }
            Tok::Sym("(") => {
                let e = self.expr(0)?;
                self.sym(")")?;
                e
            }
            Tok::Sym(s @ ("-" | "+")) => {
                // PostgreSQL folds a minus into the number right after
                // it (gram.y's doNegate), so -9223372036854775808 is one
                // literal. `-5::int` is not one: the cast binds first.
                let cast_next = self.toks.get(self.i + 1).map(|t| &t.tok)
                    == Some(&Tok::Sym("::"));
                if let Tok::Number(n) = self.peek().clone()
                    && s == "-"
                    && !cast_next
                {
                    self.next();
                    return Ok(at(number(&n, true, t.pos)?));
                }
                let e = self.expr(bp::NEG)?;
                let op = if s == "-" { UnOp::Neg } else { UnOp::Plus };
                at(Kind::Unary(op, Box::new(e)))
            }
            Tok::Word(w) => match w.as_str() {
                "null" => at(Kind::Null),
                "true" => at(Kind::Bool(true)),
                "false" => at(Kind::Bool(false)),
                "not" => {
                    let e = self.expr(bp::NOT)?;
                    at(Kind::Unary(UnOp::Not, Box::new(e)))
                }
                "cast" => {
                    self.sym("(")?;
                    let e = self.expr(0)?;
                    self.word("as")?;
                    let ty = self.type_name()?;
                    self.sym(")")?;
                    at(Kind::Cast(Box::new(e), ty, false))
                }
                // Chapter 22: SQL's CURRENT_TIMESTAMP, which pgbench's
                // script writes: now(), the host's clock (spec 13.2).
                "current_timestamp" => at(Kind::Call(
                    Ident {
                        name: "now".into(),
                        pos,
                    },
                    Vec::new(),
                )),
                // A typed literal: TIMESTAMP '2026-01-05 10:00:00', or
                // (chapter 16) JSON '{"a": 1}'.
                "timestamp" | "json" | "jsonb"
                    if matches!(self.peek(), Tok::Str(_)) =>
                {
                    let Tok::Str(s) = self.next().tok else {
                        unreachable!("checked above");
                    };
                    let ty = TypeName {
                        name: w.clone(),
                        pos,
                    };
                    at(Kind::Typed(ty, s))
                }
                _ if RESERVED.contains(&w.as_str()) => {
                    self.i = back;
                    return Err(self.unexpected());
                }
                _ => {
                    self.i = back;
                    self.name()?
                }
            },
            Tok::Quoted(_) => {
                self.i = back;
                self.name()?
            }
            _ => {
                self.i = back;
                return Err(self.unexpected());
            }
        })
    }

    /// `col`, `t.col`, or a call `f(e, ...)`.
    fn name(&mut self) -> Result<Expr, SqlError> {
        let pos = self.pos();
        let first = self.ident()?;
        if self.eat_sym(".") {
            let col = self.ident()?;
            return Ok(Expr {
                kind: Kind::Column(Some(first), col),
                pos,
            });
        }
        let json = match first.name.as_str() {
            "json_value" => Some(JsonFunc::Value),
            "json_query" => Some(JsonFunc::Query),
            "json_exists" => Some(JsonFunc::Exists),
            _ => None,
        };
        if let Some(func) = json
            && self.peek() == &Tok::Sym("(")
        {
            return Ok(Expr {
                kind: Kind::Json(Box::new(self.json_call(func)?)),
                pos,
            });
        }
        if self.peek() == &Tok::Sym("(") {
            self.next();
            if first.name == "count" && self.eat_sym("*") {
                self.sym(")")?;
                return Ok(Expr {
                    kind: Kind::CountStar,
                    pos,
                });
            }
            let args = if self.eat_sym(")") {
                Vec::new()
            } else {
                // Chapter 24: `sum(ALL x)` is `sum(x)`.
                self.eat_word("all");
                let a = self.list(|p| p.expr(0))?;
                self.sym(")")?;
                a
            };
            return Ok(Expr {
                kind: Kind::Call(first, args),
                pos,
            });
        }
        Ok(Expr {
            kind: Kind::Column(None, first),
            pos,
        })
    }
}

/// A number token's value: an `int` if it has no point and no exponent
/// and fits in 64 bits (with the minus, if `neg`), otherwise a `float`.
fn number(text: &str, neg: bool, at: usize) -> Result<Kind, SqlError> {
    if !text.contains(['.', 'e', 'E']) {
        let signed = if neg {
            format!("-{text}")
        } else {
            text.to_string()
        };
        return signed
            .parse::<i64>()
            .map(Kind::Int)
            .map_err(|_| SqlError::new("22003", "integer out of range", at));
    }
    let x: f64 = text.parse().map_err(|_| {
        SqlError::new("22P02", format!("bad number \"{text}\""), at)
    })?;
    if x.is_infinite() {
        return Err(SqlError::new(
            "22003",
            format!("\"{text}\" is out of range for type float"),
            at,
        ));
    }
    Ok(Kind::Float(F64(if neg { -x } else { x })))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn e(s: &str) -> String {
        let Stmt::Select(sel) = parse(&format!("SELECT {s}")).unwrap() else {
            panic!("not a select");
        };
        match &sel.items[0] {
            Item::Expr { expr, .. } => tree(expr),
            Item::Star(_) => "*".into(),
        }
    }

    /// A tree with every operation in brackets, to see its shape.
    fn tree(x: &Expr) -> String {
        match &x.kind {
            Kind::Binary(op, l, r) => {
                format!("({} {} {})", tree(l), op.symbol(), tree(r))
            }
            Kind::Unary(UnOp::Not, a) => format!("(NOT {})", tree(a)),
            Kind::Unary(_, a) => format!("(-{})", tree(a)),
            Kind::IsNull(a, _) => format!("({} IS NULL)", tree(a)),
            Kind::Cast(a, t, _) => format!("({}::{})", tree(a), t.name),
            _ => x.to_string(),
        }
    }

    #[test]
    fn precedence_and_associativity() {
        assert_eq!(e("1 + 2 * 3"), "(1 + (2 * 3))");
        assert_eq!(e("(1 + 2) * 3"), "((1 + 2) * 3)");
        assert_eq!(e("1 - 2 - 3"), "((1 - 2) - 3)");
        assert_eq!(e("NOT a = b AND c"), "((NOT (a = b)) AND c)");
        assert_eq!(e("a OR b AND c"), "(a OR (b AND c))");
        assert_eq!(e("a = b IS NULL"), "((a = b) IS NULL)");
        assert_eq!(e("-5::int"), "(-(5::int))");
        assert_eq!(e("-5 * 2"), "(-5 * 2)");
        assert_eq!(e("-9223372036854775808"), "-9223372036854775808");
    }

    #[test]
    fn comparisons_do_not_chain() {
        let err = parse("SELECT 1 < 2 < 3").unwrap_err();
        assert_eq!(err.msg, "syntax error at or near \"<\"");
        assert_eq!(err.pos, Some(13));
        assert!(parse("SELECT (1 < 2) < 3").is_ok());
    }

    #[test]
    fn a_bare_alias_moves_the_error() {
        let err = parse("SELECT name FORM users").unwrap_err();
        assert_eq!(err.msg, "syntax error at or near \"users\"");
        let err = parse("SELECT name FROM users WHERE").unwrap_err();
        assert_eq!(err.msg, "syntax error at end of input");
    }

    #[test]
    fn statements_split_at_semicolons_outside_strings() {
        let s =
            split("SELECT ';'; INSERT INTO t VALUES (1) ;\n -- end\n").unwrap();
        let texts: Vec<&str> = s.iter().map(|x| x.1).collect();
        assert_eq!(texts, vec!["SELECT ';'", "INSERT INTO t VALUES (1)"]);
    }
}
