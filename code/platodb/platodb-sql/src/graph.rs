//! Property graphs (chapter 17): SQL/PGQ's `CREATE PROPERTY GRAPH` and
//! `GRAPH_TABLE (g MATCH ... COLUMNS (...))`, over tables that already
//! exist (spec 5.6, 13.4.5).
//!
//! A graph stores nothing of its own. Its vertices are the rows of
//! vertex tables, its edges the rows of edge tables, and its definition
//! one row of the table `platodb_graph`, as statistics are rows of
//! `platodb_stat` (chapter 15). What makes a walk cheap is the layout of
//! the edge table: a key that starts with `(source, destination)` puts
//! every edge of one source next to each other, so a vertex's edges are
//! one prefix of keys, which the intrinsic `expand` (spec 9.3) copies
//! into a sorter. Walking edges backwards needs the same for the
//! destination: an index on `(destination)`, whose keys start with
//! `(destination, source)` (spec 5.3). `CREATE PROPERTY GRAPH` makes
//! that index if the table has none.
//!
//! A pattern compiles to nested loops in the same verified bytecode as
//! any join: one loop over a sorter per edge, and for a quantified edge
//! `{lo,hi}` one loop per hop, at most `hi` deep. Every backward jump is
//! a cursor's `next`, so the verifier accepts the program for the same
//! reason it accepts a scan; `expand` pays fuel per edge it copies, so a
//! walk over a dense graph runs out of fuel instead of running forever
//! (spec 10.6). A pattern with no upper bound is refused.

use crate::ast::{self, CreateGraph, Element, GraphForm, Ident, Pos, Stmt};
use crate::bind::{Binder, Scope, TExpr};
use crate::codegen::Gen;
use crate::index::Index;
use crate::plan::{self, How, Rel};
use crate::query::{
    self, Access, Regs, Scan, Schema, cursors, load, make_key, start, tests,
};
use crate::table::{Column, Table};
use crate::{
    Catalog, Lookup, NewIndex, PlanLine, SqlError, conjuncts, parse,
    result_name, schema,
};
use platodb_format::Value;
use platodb_format::key::Dir;
use platodb_vm::op::Op;
use platodb_vm::program::{Mode, Type};

/// The table that holds each graph's definition, by name.
pub const GRAPH_TABLE: &str = "platodb_graph";
pub const GRAPH_DEF: &str = "CREATE TABLE platodb_graph (name text, \
                             definition text NOT NULL, PRIMARY KEY (name))";

fn err(code: &'static str, msg: impl Into<String>, at: Pos) -> SqlError {
    SqlError::new(code, msg, at.0)
}

/// A graph as its definition says: vertex tables and edge tables.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Graph {
    pub name: String,
    pub vertices: Vec<String>,
    pub edges: Vec<EdgeDef>,
}

/// An edge table: its source column and the vertex table it refers to,
/// and its destination column and that one's.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct EdgeDef {
    pub table: String,
    pub source: (String, String),
    pub destination: (String, String),
}

impl Graph {
    /// Reads a definition back, as the catalog keeps it.
    pub fn parse(definition: &str) -> Result<Graph, SqlError> {
        let bad = || {
            SqlError::new(
                "XX000",
                format!("not a graph definition: {definition}"),
                0,
            )
        };
        let Stmt::CreateGraph(c) = parse(definition)? else {
            return Err(bad());
        };
        let GraphForm::Full { vertices, edges } = c.form else {
            return Err(bad());
        };
        let one = |v: &[Ident]| v.first().map(|i| i.name.clone());
        Ok(Graph {
            name: c.name.name,
            vertices: vertices.into_iter().map(|v| v.table.name).collect(),
            edges: edges
                .iter()
                .map(|e| {
                    Some(EdgeDef {
                        table: e.table.name.clone(),
                        source: (one(&e.source.0)?, e.source.1.name.clone()),
                        destination: (
                            one(&e.destination.0)?,
                            e.destination.1.name.clone(),
                        ),
                    })
                })
                .collect::<Option<_>>()
                .ok_or_else(bad)?,
        })
    }
}

/// A graph to make (a host operation): its row of `platodb_graph`, and
/// the indexes its edge tables need for walking edges backwards, each
/// filled in the same transaction.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NewGraph {
    pub name: String,
    pub definition: String,
    pub indexes: Vec<NewIndex>,
}

/// Where the edges of one vertex are, walking from column `from` to
/// column `to` of an edge table: keys that start with `(from, to)`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Adj {
    /// The table's own key.
    Key,
    /// Index `i` of the table: its entries' values are the table's keys.
    Index(usize),
}

/// The keyspace whose keys start with `(from, to)`, if the table has
/// one: its primary key, or an index on `(from)` when the primary key
/// starts with `to` (its key is then `(from, to, ...)`, spec 5.3), or
/// an index on `(from, to, ...)`.
pub fn adjacency(s: &Schema, from: usize, to: usize) -> Option<Adj> {
    let key = &s.table.key;
    if key.len() >= 2 && key[0] == from && key[1] == to {
        return Some(Adj::Key);
    }
    s.indexes
        .iter()
        .position(|ix| {
            let next = match ix.columns.get(1) {
                Some(c) => Some(*c),
                None => key.first().map(|&k| (k, Dir::Asc)),
            };
            !ix.unique
                && ix.columns[0] == (from, Dir::Asc)
                && next == Some((to, Dir::Asc))
        })
        .map(Adj::Index)
}

/// Checks a `CREATE PROPERTY GRAPH` (or `CREATE GRAPH`) against the
/// tables it names, and writes its canonical definition.
pub fn create(
    c: &CreateGraph,
    cat: &mut Catalog<'_>,
) -> Result<NewGraph, SqlError> {
    if !matches!(cat(&c.name.name)?, Lookup::Missing) {
        return Err(err(
            "42P07",
            format!("relation \"{}\" already exists", c.name.name),
            c.name.pos,
        ));
    }
    // The short form: the vertex tables in order of mention, and each
    // edge's ends the first two columns of its table's primary key.
    let (vertices, edges) = match &c.form {
        GraphForm::Full { vertices, edges } => {
            (vertices.clone(), edges.clone())
        }
        GraphForm::Short(list) => {
            let mut vs: Vec<ast::VertexTable> = Vec::new();
            let mut es = Vec::new();
            for (e, v, w) in list {
                for t in [v, w] {
                    if !vs.iter().any(|x| x.table.name == t.name) {
                        vs.push(ast::VertexTable {
                            table: t.clone(),
                            key: None,
                        });
                    }
                }
                let s = schema(e, cat)?;
                let t = &s.table;
                if t.key.len() < 2 {
                    return Err(err(
                        "0A000",
                        format!(
                            "CREATE GRAPH takes an edge's source and \
                             destination from the first two columns of its \
                             table's primary key, and \"{}\" has one; use \
                             CREATE PROPERTY GRAPH",
                            t.name
                        ),
                        e.pos,
                    ));
                }
                let col = |i: usize| Ident {
                    name: t.columns[t.key[i]].name.clone(),
                    pos: e.pos,
                };
                es.push(ast::EdgeTable {
                    table: e.clone(),
                    key: None,
                    source: (vec![col(0)], v.clone(), Vec::new()),
                    destination: (vec![col(1)], w.clone(), Vec::new()),
                });
            }
            (vs, es)
        }
    };
    // A vertex table's key is its primary key, of one column.
    let mut vkeys: Vec<(String, Ident, Type)> = Vec::new();
    let mut canon_v = Vec::new();
    for v in &vertices {
        if vkeys.iter().any(|x| x.0 == v.table.name) {
            return Err(err(
                "42712",
                format!(
                    "table \"{}\" is a vertex table more than once",
                    v.table.name
                ),
                v.table.pos,
            ));
        }
        let s = schema(&v.table, cat)?;
        let t = &s.table;
        let pk: Vec<String> =
            t.key.iter().map(|&k| t.columns[k].name.clone()).collect();
        if pk.len() != 1 {
            return Err(err(
                "0A000",
                format!(
                    "a vertex table's key is its primary key of one column \
                     in platodb, and \"{}\" has {}",
                    t.name,
                    pk.len()
                ),
                v.table.pos,
            ));
        }
        if let Some(k) = &v.key {
            let names: Vec<String> = k.iter().map(|i| i.name.clone()).collect();
            if names != pk {
                return Err(err(
                    "0A000",
                    format!(
                        "a vertex table's key is its primary key in platodb: \
                         ({})",
                        pk.join(", ")
                    ),
                    k[0].pos,
                ));
            }
        }
        let key = Ident {
            name: pk[0].clone(),
            pos: v.table.pos,
        };
        vkeys.push((t.name.clone(), key.clone(), t.ty(t.key[0])));
        canon_v.push(ast::VertexTable {
            table: v.table.clone(),
            key: Some(vec![key]),
        });
    }
    let mut canon_e = Vec::new();
    let mut indexes: Vec<NewIndex> = Vec::new();
    let mut seen: Vec<String> = Vec::new();
    for e in &edges {
        if seen.contains(&e.table.name) {
            return Err(err(
                "42712",
                format!(
                    "table \"{}\" is an edge table more than once",
                    e.table.name
                ),
                e.table.pos,
            ));
        }
        seen.push(e.table.name.clone());
        let mut s = schema(&e.table, cat)?;
        let t = &s.table;
        let pk: Vec<Ident> = t
            .key
            .iter()
            .map(|&k| Ident {
                name: t.columns[k].name.clone(),
                pos: e.table.pos,
            })
            .collect();
        if let Some(k) = &e.key {
            let a: Vec<&String> = k.iter().map(|i| &i.name).collect();
            let b: Vec<&String> = pk.iter().map(|i| &i.name).collect();
            if a != b {
                return Err(err(
                    "0A000",
                    "an edge table's key is its primary key in platodb",
                    k[0].pos,
                ));
            }
        }
        // Each end: one column of the edge table, of the type of the key
        // of a vertex table the graph has.
        let mut ends = Vec::new();
        for (cols, vt, vk) in [&e.source, &e.destination] {
            let Some(vkey) = vkeys.iter().find(|x| x.0 == vt.name) else {
                return Err(err(
                    "42704",
                    format!(
                        "table \"{}\" is not a vertex table of property \
                         graph \"{}\"",
                        vt.name, c.name.name
                    ),
                    vt.pos,
                ));
            };
            if !vk.is_empty() && (vk.len() != 1 || vk[0].name != vkey.1.name) {
                return Err(err(
                    "0A000",
                    format!(
                        "an edge refers to a vertex by its key in platodb: \
                         {} ({})",
                        vt.name, vkey.1.name
                    ),
                    vk[0].pos,
                ));
            }
            if cols.len() != 1 {
                return Err(err(
                    "0A000",
                    "an edge's source and destination are one column each \
                     in platodb",
                    cols.first().map_or(e.table.pos, |c| c.pos),
                ));
            }
            let Some(n) = t.columns.iter().position(|x| x.name == cols[0].name)
            else {
                return Err(err(
                    "42703",
                    format!(
                        "column \"{}\" of relation \"{}\" does not exist",
                        cols[0].name, t.name
                    ),
                    cols[0].pos,
                ));
            };
            if t.columns[n].ty != vkey.2 {
                return Err(err(
                    "42804",
                    format!(
                        "column \"{}\" is of type {}, and the key of \"{}\" \
                         is of type {}",
                        cols[0].name,
                        t.columns[n].ty.name(),
                        vt.name,
                        vkey.2.name()
                    ),
                    cols[0].pos,
                ));
            }
            ends.push((n, vt.clone(), vkey.1.clone()));
        }
        let (src, dst) = (ends[0].0, ends[1].0);
        // The edges of a vertex as a prefix of keys, both ways: what
        // the table lacks, an index gives.
        for (from, to) in [(src, dst), (dst, src)] {
            if adjacency(&s, from, to).is_some() {
                continue;
            }
            let t = &s.table;
            let (name, cols) = if t.key.first() == Some(&to) {
                (format!("{}_{}", t.name, t.columns[from].name), vec![from])
            } else {
                (
                    format!(
                        "{}_{}_{}",
                        t.name, t.columns[from].name, t.columns[to].name
                    ),
                    vec![from, to],
                )
            };
            if !matches!(cat(&name)?, Lookup::Missing)
                || indexes.iter().any(|i| i.name == name)
            {
                return Err(err(
                    "42P07",
                    format!(
                        "relation \"{name}\" already exists, and the graph \
                         needs an index of that name on {} ({})",
                        t.name,
                        cols.iter()
                            .map(|&c| t.columns[c].name.clone())
                            .collect::<Vec<_>>()
                            .join(", ")
                    ),
                    e.table.pos,
                ));
            }
            let text = format!(
                "CREATE INDEX {name} ON {} ({})",
                t.name,
                cols.iter()
                    .map(|&c| t.columns[c].name.clone())
                    .collect::<Vec<_>>()
                    .join(", ")
            );
            let Stmt::CreateIndex(ci) = parse(&text)? else {
                unreachable!("an index");
            };
            let ix = Index::new(&ci, &mut s.table)?;
            indexes.push(NewIndex {
                name: ix.name.clone(),
                table: s.table.name.clone(),
                key_types: ix.key_types(&s.table),
                definition: ix.definition(&s.table),
            });
            s.indexes.push(ix);
        }
        let col = |n: usize| {
            vec![Ident {
                name: s.table.columns[n].name.clone(),
                pos: e.table.pos,
            }]
        };
        canon_e.push(ast::EdgeTable {
            table: e.table.clone(),
            key: Some(pk),
            source: (col(src), ends[0].1.clone(), vec![ends[0].2.clone()]),
            destination: (col(dst), ends[1].1.clone(), vec![ends[1].2.clone()]),
        });
    }
    let canon = CreateGraph {
        name: c.name.clone(),
        form: GraphForm::Full {
            vertices: canon_v,
            edges: canon_e,
        },
    };
    Ok(NewGraph {
        name: c.name.name.clone(),
        definition: canon.to_string(),
        indexes,
    })
}

/// The graph a name names, from the catalog.
pub fn lookup(name: &Ident, cat: &mut Catalog<'_>) -> Result<Graph, SqlError> {
    match cat(&name.name)? {
        Lookup::Graph(def) => Graph::parse(&def),
        Lookup::Missing => Err(err(
            "42P01",
            format!("property graph \"{}\" does not exist", name.name),
            name.pos,
        )),
        _ => Err(err(
            "42809",
            format!("\"{}\" is not a property graph", name.name),
            name.pos,
        )),
    }
}

/// One element of a pattern, bound.
#[derive(Debug, Clone)]
pub struct Elem {
    pub var: Option<String>,
    pub schema: Schema,
    /// The number of its first column, past every column of the query.
    pub base: usize,
    /// The element before it in the pattern with the same variable: the
    /// same vertex, met again.
    pub same: Option<usize>,
    pub edge: Option<EdgeElem>,
}

#[derive(Debug, Clone, Copy)]
pub struct EdgeElem {
    /// `->`: the vertex on the left is the edge's source.
    pub right: bool,
    pub quant: Option<(u32, u32)>,
    /// The edge table's source and destination columns.
    pub src: usize,
    pub dst: usize,
}

/// A GRAPH_TABLE, bound: one loop nest inside the stored tables' loops.
#[derive(Debug, Clone)]
pub struct GraphBound {
    /// Its place in `Bound::tables`.
    pub table: usize,
    pub graph: String,
    /// Vertex, edge, vertex, ...: the path pattern, in its order.
    pub elems: Vec<Elem>,
    /// The conditions of its WHERE clauses, the elements' and its own.
    pub filter: Vec<TExpr>,
    /// COLUMNS: the expressions of its output columns.
    pub cols: Vec<TExpr>,
    /// The columns of its elements, numbered from `elems[0].base`.
    pub width: usize,
    /// The conditions of the query that read its output columns.
    pub tests: Vec<TExpr>,
}

/// Binds a GRAPH_TABLE whose output columns start at `base` (its
/// elements' columns follow them). Returns its table, as FROM sees it,
/// and its binding.
pub fn bind(
    gt: &ast::GraphTable,
    alias: Option<&Ident>,
    base: usize,
    table: usize,
    cat: &mut Catalog<'_>,
    params: &mut Vec<Option<Type>>,
) -> Result<(Schema, GraphBound), SqlError> {
    let graph = lookup(&gt.graph, cat)?;
    let n = gt.path.len();
    // Each element's table: its label, or what the edges beside it say.
    let edge_def = |p: &ast::Pattern, at: Pos| -> Result<&EdgeDef, SqlError> {
        match &p.label {
            Some(l) => graph
                .edges
                .iter()
                .find(|e| e.table == l.name)
                .ok_or_else(|| {
                    err(
                        "42704",
                        format!(
                            "property graph \"{}\" has no edge table \"{}\"",
                            graph.name, l.name
                        ),
                        l.pos,
                    )
                }),
            None if graph.edges.len() == 1 => Ok(&graph.edges[0]),
            None => Err(err(
                "0A000",
                format!(
                    "property graph \"{}\" has more than one edge table: \
                     name one with IS",
                    graph.name
                ),
                at,
            )),
        }
    };
    let mut tables: Vec<Option<String>> = vec![None; n];
    let mut pos: Vec<Pos> = vec![gt.graph.pos; n];
    for (i, el) in gt.path.iter().enumerate() {
        let Element::Edge(p, right, q) = el else {
            continue;
        };
        let at = p
            .label
            .as_ref()
            .or(p.var.as_ref())
            .map_or(gt.graph.pos, |l| l.pos);
        pos[i] = at;
        let e = edge_def(p, at)?;
        if q.is_some() && (p.var.is_some() || p.filter.is_some()) {
            return Err(err(
                "0A000",
                "a variable or WHERE on a quantified edge is not supported \
                 in platodb",
                at,
            ));
        }
        if q.is_some() && e.source.1 != e.destination.1 {
            return Err(err(
                "0A000",
                format!(
                    "a quantified edge goes from a vertex table to itself in \
                     platodb, and \"{}\" goes from \"{}\" to \"{}\"",
                    e.table, e.source.1, e.destination.1
                ),
                at,
            ));
        }
        tables[i] = Some(e.table.clone());
        let (left, rt) = if *right {
            (&e.source.1, &e.destination.1)
        } else {
            (&e.destination.1, &e.source.1)
        };
        for (v, want) in [(i - 1, left), (i + 1, rt)] {
            match &tables[v] {
                Some(t) if t != want => {
                    return Err(err(
                        "0A000",
                        format!(
                            "edge table \"{}\" does not connect \"{}\" there \
                             (its edges go from \"{}\" to \"{}\")",
                            e.table, t, e.source.1, e.destination.1
                        ),
                        at,
                    ));
                }
                _ => tables[v] = Some(want.clone()),
            }
        }
    }
    for (i, el) in gt.path.iter().enumerate() {
        let Element::Vertex(p) = el else { continue };
        if let Some(v) = &p.var {
            pos[i] = v.pos;
        }
        match (&p.label, &tables[i]) {
            (Some(l), _) if !graph.vertices.contains(&l.name) => {
                return Err(err(
                    "42704",
                    format!(
                        "property graph \"{}\" has no vertex table \"{}\"",
                        graph.name, l.name
                    ),
                    l.pos,
                ));
            }
            (Some(l), Some(t)) if *t != l.name => {
                return Err(err(
                    "0A000",
                    format!(
                        "vertex \"{}\" is a row of \"{t}\" by its edges, not \
                         of \"{}\"",
                        p.var.as_ref().map_or("?", |v| v.name.as_str()),
                        l.name
                    ),
                    l.pos,
                ));
            }
            (Some(l), None) => tables[i] = Some(l.name.clone()),
            (None, None) if graph.vertices.len() == 1 => {
                tables[i] = Some(graph.vertices[0].clone())
            }
            (None, None) => {
                return Err(err(
                    "0A000",
                    format!(
                        "property graph \"{}\" has more than one vertex \
                         table: name one with IS",
                        graph.name
                    ),
                    gt.graph.pos,
                ));
            }
            _ => {}
        }
    }
    // The elements, their columns after the output columns.
    let mut elems: Vec<Elem> = Vec::new();
    let mut next = base + gt.columns.len();
    for (i, el) in gt.path.iter().enumerate() {
        let (p, edge) = match el {
            Element::Vertex(p) => (p, None),
            Element::Edge(p, right, q) => {
                let e = edge_def(p, pos[i])?;
                (p, Some((e.clone(), *right, *q)))
            }
        };
        let name = Ident {
            name: tables[i].clone().expect("a table"),
            pos: pos[i],
        };
        let s = schema(&name, cat)?;
        let var = p.var.as_ref().map(|v| v.name.clone());
        let same = match &var {
            Some(v) => elems.iter().position(|x| x.var.as_ref() == Some(v)),
            None => None,
        };
        if let Some(j) = same {
            let at = p.var.as_ref().expect("a variable").pos;
            if edge.is_some() || elems[j].edge.is_some() {
                return Err(err(
                    "42712",
                    format!(
                        "variable \"{}\" names more than one element",
                        var.as_deref().unwrap_or("")
                    ),
                    at,
                ));
            }
            if elems[j].schema.table.name != s.table.name {
                return Err(err(
                    "0A000",
                    format!(
                        "vertex \"{}\" is a row of \"{}\" and of \"{}\"",
                        var.as_deref().unwrap_or(""),
                        elems[j].schema.table.name,
                        s.table.name
                    ),
                    at,
                ));
            }
        }
        let edge = match edge {
            None => None,
            Some((e, right, quant)) => {
                let col = |c: &str| {
                    s.table.columns.iter().position(|x| x.name == c).ok_or_else(
                        || {
                            err(
                                "42703",
                                format!(
                                    "column \"{c}\" of relation \"{}\" does \
                                     not exist",
                                    s.table.name
                                ),
                                pos[i],
                            )
                        },
                    )
                };
                Some(EdgeElem {
                    right,
                    quant,
                    src: col(&e.source.0)?,
                    dst: col(&e.destination.0)?,
                })
            }
        };
        let b = match same {
            Some(j) => elems[j].base,
            None => {
                let b = next;
                next += s.table.width();
                b
            }
        };
        elems.push(Elem {
            var,
            schema: s,
            base: b,
            same,
            edge,
        });
    }
    let width = next - (base + gt.columns.len());
    // The scope: each named element once, under its variable.
    let mut b = Binder::new(Scope {
        tables: elems
            .iter()
            .filter(|e| e.var.is_some() && e.same.is_none())
            .map(|e| (&e.schema.table, e.var.clone().expect("named"), e.base))
            .collect(),
    });
    b.params = std::mem::take(params);
    b.aggs = Err("GRAPH_TABLE");
    let mut filter = Vec::new();
    let wheres = gt
        .path
        .iter()
        .filter_map(|el| match el {
            Element::Vertex(p) | Element::Edge(p, ..) => {
                p.filter.as_ref().map(|f| (f, p.var.is_some()))
            }
        })
        .chain(gt.filter.iter().map(|f| (f, true)));
    for (w, named) in wheres {
        if !named {
            return Err(err(
                "0A000",
                "an element's WHERE needs a variable to name its columns in \
                 platodb",
                w.pos,
            ));
        }
        let e = b.bind(w, Some(Type::Bool))?;
        if e.ty() != Type::Bool {
            return Err(err(
                "42804",
                format!(
                    "argument of WHERE must be type bool, not type {}",
                    e.ty().name()
                ),
                w.pos,
            ));
        }
        conjuncts(e, &mut filter);
    }
    let mut cols = Vec::new();
    let mut columns: Vec<Column> = Vec::new();
    for (e, a) in &gt.columns {
        let want = match b.natural(e)? {
            None => Some(Type::Text),
            Some(_) => None,
        };
        let x = b.bind(e, want)?;
        let name = a
            .as_ref()
            .map_or_else(|| result_name(e), |a| a.name.clone());
        if columns.iter().any(|c| c.name == name) {
            return Err(err(
                "42701",
                format!("duplicate GRAPH_TABLE column name: {name}"),
                a.as_ref().map_or(e.pos, |a| a.pos),
            ));
        }
        columns.push(Column {
            name,
            ty: x.ty(),
            not_null: false,
        });
        cols.push(x);
    }
    *params = std::mem::take(&mut b.params);
    let s = Schema {
        table: Table {
            name: alias.map_or("graph_table".into(), |a| a.name.clone()),
            columns,
            key: Vec::new(),
            virt: Vec::new(),
            layout: Default::default(),
            rowid: false,
        },
        indexes: Vec::new(),
        stats: None,
        copy: None,
    };
    Ok((
        s,
        GraphBound {
            table,
            graph: graph.name,
            elems,
            filter,
            cols,
            width,
            tests: Vec::new(),
        },
    ))
}

/// How one edge of the walk is written: its keyspace of adjacency, the
/// cursors, and what of it the query reads.
struct Hop {
    /// The element: an edge.
    e: usize,
    /// The vertex the hop starts at and the one it ends at.
    from: usize,
    to: usize,
    /// Walking from source to destination (true), or back.
    along: bool,
    adj: Adj,
    /// The cursor on the adjacency keyspace (the table or the index).
    ce: u32,
    /// The table's cursor, when the edge's columns are read through an
    /// index.
    ct: Option<u32>,
    /// One sorter per hop it may make (`hi` of a quantifier), and for a
    /// quantified edge the sorter of the vertices it ends at.
    levels: Vec<u32>,
    out: Option<u32>,
    /// The vertex's table cursor, if its row must be read.
    cv: Option<u32>,
    /// The column the hop ends at may be NULL (it is not in the table's
    /// key): such an edge leads nowhere.
    nullable: bool,
}

/// A GRAPH_TABLE's program, planned: written in three parts around the
/// query's `begin` and the cursors' `open`.
pub struct GraphPlan {
    /// The elements' indexes in the order the walk meets them.
    walk: Vec<usize>,
    /// The first vertex: how it is found, and its tests.
    access: Access,
    first_tests: Vec<TExpr>,
    tc: u32,
    ic: Option<u32>,
    hops: Vec<Hop>,
    /// The conditions tested at each step of the walk (by position).
    at: Vec<Vec<TExpr>>,
    /// Every column the walk reads, by element.
    used: Vec<Vec<usize>>,
    /// The register holding each vertex's key, by element.
    ids: Vec<Option<u32>>,
    /// The cursors to open after `begin`.
    pub open: Vec<u32>,
}

/// The element that owns column `c`: the first one with that base.
fn owner(gb: &GraphBound, c: usize) -> Option<usize> {
    gb.elems
        .iter()
        .position(|e| c >= e.base && c < e.base + e.schema.table.width())
}

/// The columns a walk reads: the conditions', the output columns', and
/// each vertex's key, which every hop needs.
fn walk_need(gb: &GraphBound) -> Vec<usize> {
    let mut need = Vec::new();
    for e in gb.filter.iter().chain(&gb.cols) {
        e.columns(&mut need);
    }
    need
}

/// The conditions of the pattern that read element `i` alone.
fn only(gb: &GraphBound, i: usize) -> Vec<TExpr> {
    let e = &gb.elems[i];
    gb.filter
        .iter()
        .filter(|x| {
            let mut c = Vec::new();
            x.columns(&mut c);
            c.iter()
                .all(|&c| c >= e.base && c < e.base + e.schema.table.width())
        })
        .cloned()
        .collect()
}

/// The planner's way to element `i` as a walk's first vertex, by its own
/// conditions alone: a seek by its key beats a scan.
fn first_step(gb: &GraphBound, i: usize, opts: &plan::Options) -> plan::Step {
    let e = &gb.elems[i];
    let rels = [Rel {
        s: &e.schema,
        called: e.var.clone().unwrap_or_else(|| e.schema.table.name.clone()),
        base: e.base,
        walk: None,
    }];
    let mut need = walk_need(gb);
    need.push(e.base + e.schema.table.key[0]);
    let p = plan::plan(&rels, only(gb, i), &need, opts);
    p.steps.into_iter().next().expect("one step")
}

/// A table's rows, as the planner counts them.
fn rows_of(s: &Schema) -> f64 {
    match &s.stats {
        Some(st) => (st.rows as f64).max(1.0),
        None => plan::DEFAULT_ROWS,
    }
}

/// Chapter 18: the walk as the planner sees it. Each hop multiplies the
/// walks by the edge table's rows over the vertex table's (the average
/// degree, from ANALYZE's row counts, or the planner's defaults) and
/// costs a seek into the adjacency keyspace plus a row per edge copied.
/// A quantified edge adds up its levels. Only `* /` and `+`, as in
/// plan.rs.
pub fn estimate(gb: &GraphBound, opts: &plan::Options) -> plan::WalkEst {
    let n = gb.elems.len();
    let (mut per_start, mut cost) = (1.0, 0.0);
    for k in (1..n).step_by(2) {
        let el = &gb.elems[k];
        let ed = el.edge.expect("an edge");
        let edges = rows_of(&el.schema);
        let from = rows_of(&gb.elems[k - 1].schema);
        let degree = edges / from;
        let hop = plan::seek_cost(edges) + degree * plan::ROW;
        match ed.quant {
            None => {
                cost += per_start * hop;
                per_start *= degree;
            }
            Some((lo, hi)) => {
                let (mut level, mut total) = (per_start, 0.0);
                if lo == 0 {
                    total += per_start;
                }
                for d in 1..=hi {
                    cost += level * hop;
                    level *= degree;
                    if d >= lo {
                        total += level;
                    }
                }
                per_start = total;
            }
        }
    }
    let (s0, s1) = (first_step(gb, 0, opts), first_step(gb, n - 1, opts));
    let first = if n > 1 && s1.cost < s0.cost { s1 } else { s0 };
    // The ends: output columns that are the first or the last vertex's
    // whole key.
    let mut ends = Vec::new();
    for (j, e) in gb.cols.iter().enumerate() {
        let TExpr::Column(c, _) = e else { continue };
        for i in [0, n - 1] {
            let el = &gb.elems[i];
            if el.schema.table.key.len() == 1
                && *c == el.base + el.schema.table.key[0]
                && !ends.iter().any(|x: &(usize, f64)| x.0 == j)
            {
                ends.push((j, rows_of(&el.schema)));
            }
        }
    }
    plan::WalkEst {
        per_start,
        cost,
        own_rows: first.rows * per_start,
        own_cost: first.cost + first.rows * cost,
        ends,
    }
}

/// The first part, before `begin`: the walk's direction, its cursors,
/// the registers of its columns, its constants hoisted. `drive` is the
/// planner's choice (chapter 18): start at the vertex whose key is this
/// value, at the end of the pattern whose key is this output column.
pub fn prepare(
    g: &mut Gen,
    gb: &GraphBound,
    drive: Option<(usize, &TExpr)>,
) -> GraphPlan {
    let n = gb.elems.len();
    let key_col = |i: usize| gb.elems[i].schema.table.key[0];
    let need = walk_need(gb);
    // Start from the end whose first vertex costs less to find: a seek
    // by its key beats a scan. Ties start where the pattern does. A
    // walk the planner drives starts at the end it names.
    let (reverse, access, first_tests) = match drive {
        Some((col, v)) => {
            let TExpr::Column(c, _) = &gb.cols[col] else {
                unreachable!("the planner drives a walk by a key column");
            };
            let o = owner(gb, *c).expect("an element's column");
            let last = gb.elems[n - 1].same.unwrap_or(n - 1);
            let reverse = o != 0 && o == last;
            let w = if reverse { n - 1 } else { 0 };
            (reverse, Access::Seek(vec![v.clone()]), only(gb, w))
        }
        None => {
            let (s0, s1) =
                (first_step(gb, 0, &g.opts), first_step(gb, n - 1, &g.opts));
            let reverse = n > 1 && s1.cost < s0.cost;
            let first = if reverse { s1 } else { s0 };
            match first.how {
                How::Scan(a) => (reverse, a, first.tests),
                How::Hash { .. } => unreachable!("one table has no join"),
            }
        }
    };
    let walk: Vec<usize> = if reverse {
        (0..n).rev().collect()
    } else {
        (0..n).collect()
    };
    // Where in the walk each element's columns become known: at its
    // first meeting.
    let mut seen_at = vec![usize::MAX; n];
    for (k, &i) in walk.iter().enumerate() {
        let canon = gb.elems[i].same.unwrap_or(i);
        if seen_at[canon] == usize::MAX {
            seen_at[canon] = k;
        }
    }
    let mut at: Vec<Vec<TExpr>> = vec![Vec::new(); n];
    for e in &gb.filter {
        let mut c = Vec::new();
        e.columns(&mut c);
        let k = c
            .iter()
            .filter_map(|&c| owner(gb, c).map(|o| seen_at[o]))
            .max()
            .unwrap_or(0);
        at[k].push(e.clone());
    }
    // The first vertex's own conditions are the planner's (`first_tests`
    // and its access); drop them from step 0.
    let firsts = only(gb, walk[0]);
    at[0].retain(|e| !firsts.contains(e));
    let mut used: Vec<Vec<usize>> = vec![Vec::new(); n];
    let mut all = need.clone();
    for e in access.exprs() {
        e.columns(&mut all);
    }
    for &c in &all {
        if let Some(o) = owner(gb, c)
            && !used[o].contains(&c)
        {
            used[o].push(c);
        }
    }
    // Homes: every column read, and every vertex's key.
    let mut ids = vec![None; n];
    for (i, e) in gb.elems.iter().enumerate() {
        if e.edge.is_some() {
            continue;
        }
        let canon = e.same.unwrap_or(i);
        let c = gb.elems[canon].base + key_col(canon);
        if !used[canon].contains(&c) {
            used[canon].push(c);
        }
    }
    for u in &used {
        for &c in u {
            if g.home[c].is_none() {
                let o = owner(gb, c).expect("an element's column");
                let e = &gb.elems[o];
                g.home[c] = Some(g.reg(e.schema.table.ty(c - e.base)));
            }
        }
    }
    for (i, e) in gb.elems.iter().enumerate() {
        if e.edge.is_none() {
            let canon = e.same.unwrap_or(i);
            ids[i] = g.home[gb.elems[canon].base + key_col(canon)];
        }
    }
    // Constants, once, before the loops.
    for e in access.exprs() {
        g.hoist(e);
    }
    for e in first_tests
        .iter()
        .chain(at.iter().flatten())
        .chain(&gb.cols)
    {
        g.hoist(e);
    }
    for e in &gb.tests {
        g.hoist(e);
    }
    // Cursors.
    let s = &gb.elems[walk[0]].schema;
    let (tc, ic) = cursors(g, s, &access, Mode::Read);
    let mut open: Vec<u32> = [Some(tc), ic].into_iter().flatten().collect();
    let mut hops = Vec::new();
    let mut fetched = vec![false; n];
    fetched[gb.elems[walk[0]].same.unwrap_or(walk[0])] = true;
    for k in (1..n).step_by(2) {
        let (from, e, to) = (walk[k - 1], walk[k], walk[k + 1]);
        let el = &gb.elems[e];
        let ed = el.edge.expect("an edge");
        // The walk goes along the edge when it meets the source first.
        let along = ed.right != reverse;
        let (fc, tcol) = if along {
            (ed.src, ed.dst)
        } else {
            (ed.dst, ed.src)
        };
        let adj = adjacency(&el.schema, fc, tcol)
            .expect("CREATE PROPERTY GRAPH made the index each way needs");
        let ce = match adj {
            Adj::Key => g.cursor(&el.schema.table.name, Mode::Read),
            Adj::Index(i) => g.cursor(&el.schema.indexes[i].name, Mode::Read),
        };
        open.push(ce);
        let ct = match adj {
            Adj::Index(_) if !used[e].is_empty() => {
                let c = g.cursor(&el.schema.table.name, Mode::Read);
                open.push(c);
                Some(c)
            }
            _ => None,
        };
        let hi = ed.quant.map_or(1, |q| q.1);
        let levels: Vec<u32> = (0..hi).map(|_| g.sorter()).collect();
        let out = ed.quant.map(|_| g.sorter());
        // The vertex's row, if the query reads more of it than its key.
        let canon = gb.elems[to].same.unwrap_or(to);
        let key = gb.elems[canon].base + key_col(canon);
        let cv = (!fetched[canon] && used[canon].iter().any(|&c| c != key))
            .then(|| {
                let c =
                    g.cursor(&gb.elems[canon].schema.table.name, Mode::Read);
                open.push(c);
                c
            });
        fetched[canon] = true;
        let nullable = !el.schema.table.key.contains(&tcol);
        hops.push(Hop {
            nullable,
            e,
            from,
            to,
            along,
            adj,
            ce,
            ct,
            levels,
            out,
            cv,
        });
    }
    GraphPlan {
        walk,
        access,
        first_tests,
        tc,
        ic,
        hops,
        at,
        used,
        ids,
        open,
    }
}

fn scan(tc: u32, base: usize) -> Scan {
    Scan {
        tc,
        base,
        step: None,
        top: 0,
        to_next: Vec::new(),
        to_end: Vec::new(),
        regs: Regs::default(),
        covering: None,
        group: None,
        to_group: Vec::new(),
        counted: None,
    }
}

/// The third part, at the walk's place among the query's loops (chapter
/// 18: where the planner put it; chapter 17: after the stored tables'):
/// the walk's loops, each pushed on `scans` (the query closes them,
/// innermost first), and in the innermost one the output columns and
/// the query's conditions on them. Returns the plan's lines, numbered
/// from `n`, the first after `lead` (`nested loop, `).
#[allow(clippy::too_many_arguments)]
pub fn emit(
    g: &mut Gen,
    gb: &GraphBound,
    gp: &GraphPlan,
    out_base: usize,
    names: &[String],
    n: usize,
    lead: &str,
    scans: &mut Vec<Scan>,
    marks: &mut Vec<u32>,
) -> Vec<PlanLine> {
    let mut lines = Vec::new();
    let text = |e: &TExpr| plan::text(e, names);
    let filter = |tests: &[&TExpr]| -> String {
        if tests.is_empty() {
            return String::new();
        }
        let t: Vec<String> = tests.iter().map(|e| text(e)).collect();
        format!(", filter {}", t.join(" AND "))
    };
    let called = |i: usize| -> String {
        gb.elems[i].var.clone().unwrap_or_else(|| "()".into())
    };
    // The first vertex: an access like any table's.
    let v0 = gp.walk[0];
    let e0 = &gb.elems[v0];
    let s0 = &e0.schema;
    let local: Vec<usize> = gp.used[v0].iter().map(|c| c - e0.base).collect();
    let mut sc = start(g, s0, &gp.access, gp.tc, gp.ic, &local, e0.base);
    let mut first = Vec::new();
    for e in &gp.first_tests {
        e.columns(&mut first);
    }
    load(g, s0, &mut sc, &first);
    tests(g, &mut sc, &gp.first_tests);
    load(g, s0, &mut sc, &gp.used[v0]);
    tests(g, &mut sc, &gp.at[0]);
    marks.push(g.here());
    let who = match &e0.var {
        Some(v) => v.clone(),
        None => s0.table.name.clone(),
    };
    let all: Vec<&TExpr> = gp.first_tests.iter().chain(&gp.at[0]).collect();
    lines.push(PlanLine {
        text: format!(
            "{n} {lead}graph {}: {}{}",
            gb.graph,
            query::describe(s0, &who, e0.base, &gp.access, names, &local),
            filter(&all)
        ),
        est: String::new(),
        pc: marks.last().copied(),
    });
    scans.push(sc);
    for (h, hop) in gp.hops.iter().enumerate() {
        let k = 2 * h + 1;
        let el = &gb.elems[hop.e];
        let ed = el.edge.expect("an edge");
        let cur = gp.ids[hop.from].expect("a vertex's key");
        let to = &gb.elems[hop.to];
        let canon = to.same.unwrap_or(hop.to);
        let key_ty = to.schema.table.ty(to.schema.table.key[0]);
        // The neighbor's key: into the vertex's register at its first
        // meeting, else into a scratch one, compared with the first.
        let first_meet = gp.walk[..2 * h + 2]
            .iter()
            .all(|&i| gb.elems[i].same.unwrap_or(i) != canon);
        let nb = if first_meet {
            gp.ids[hop.to].expect("a vertex's key")
        } else {
            g.reg(key_ty)
        };
        let mut sc = match ed.quant {
            None => {
                let l = hop.levels[0];
                g.op(Op::Expand, [l, hop.ce, cur]);
                let mut sc = scan(l, el.base);
                sc.to_end.push(g.op(Op::First, [l, 0, 0]));
                sc.top = g.here();
                sc.step = Some(l);
                let rk = g.reg(Type::Bytes);
                g.op(Op::Key, [rk, l, 0]);
                g.op(Op::KeyColumn, [nb, rk, 1]);
                if hop.nullable {
                    sc.to_next.push(g.op(Op::JumpIfNull, [nb, 0, 0]));
                }
                // The edge's own columns: from the sorter's pair, which
                // is the edge's row, or through the index's entry.
                if !gp.used[hop.e].is_empty() {
                    match hop.adj {
                        Adj::Key => {
                            sc.regs.key = Some(rk);
                            load(g, &el.schema, &mut sc, &gp.used[hop.e]);
                        }
                        Adj::Index(_) => {
                            let ct = hop.ct.expect("the edge table");
                            let v = g.reg(Type::Bytes);
                            g.op(Op::Value, [v, l, 0]);
                            let tk = g.reg(Type::Bytes);
                            g.op(Op::Column, [tk, v, 0]);
                            sc.to_next.push(g.op(Op::JumpIfNull, [tk, 0, 0]));
                            sc.to_next.push(g.op(Op::SeekEq, [ct, tk, 0]));
                            let mut se = scan(ct, el.base);
                            load(g, &el.schema, &mut se, &gp.used[hop.e]);
                        }
                    }
                }
                sc
            }
            Some((lo, hi)) => {
                // Every walk of lo to hi hops: one loop per hop, nested,
                // each end vertex put in `out`; then a loop over `out`.
                let out = hop.out.expect("a sorter of ends");
                g.op(Op::Open, [out, 0, 0]);
                if lo == 0 {
                    let kk = make_key(g, &[cur], &[key_ty], &[Dir::Asc]);
                    g.op(Op::Put, [out, kk, kk]);
                }
                let mut frames = Vec::new();
                let mut r = cur;
                for d in 1..=hi {
                    let l = hop.levels[d as usize - 1];
                    g.op(Op::Expand, [l, hop.ce, r]);
                    let empty = g.op(Op::First, [l, 0, 0]);
                    let top = g.here();
                    let rk = g.reg(Type::Bytes);
                    g.op(Op::Key, [rk, l, 0]);
                    let rd = g.reg(key_ty);
                    g.op(Op::KeyColumn, [rd, rk, 1]);
                    let null =
                        hop.nullable.then(|| g.op(Op::JumpIfNull, [rd, 0, 0]));
                    if d >= lo {
                        let kk = make_key(g, &[rd], &[key_ty], &[Dir::Asc]);
                        g.op(Op::Put, [out, kk, kk]);
                    }
                    frames.push((l, top, empty, null));
                    r = rd;
                }
                for (l, top, empty, null) in frames.into_iter().rev() {
                    let next = g.op(Op::Next, [l, top, 0]) as u32;
                    if let Some(j) = null {
                        g.patch_label(j, next);
                    }
                    let here = g.here();
                    g.patch_label(empty, here);
                }
                let mut sc = scan(out, el.base);
                sc.to_end.push(g.op(Op::First, [out, 0, 0]));
                sc.top = g.here();
                sc.step = Some(out);
                let rk = g.reg(Type::Bytes);
                g.op(Op::Key, [rk, out, 0]);
                g.op(Op::KeyColumn, [nb, rk, 0]);
                sc
            }
        };
        if !first_meet {
            let t = *sc.regs.test.get_or_insert_with(|| g.reg(Type::Bool));
            let id = gp.ids[canon].expect("a vertex's key");
            g.op(Op::Eq, [t, nb, id]);
            sc.to_next.push(g.op(Op::JumpIfNot, [t, 0, 0]));
        }
        // The conditions known once the edge is: tested before the
        // vertex's row is read.
        tests(g, &mut sc, &gp.at[k]);
        if let Some(cv) = hop.cv {
            let kk = make_key(g, &[nb], &[key_ty], &[Dir::Asc]);
            sc.to_next.push(g.op(Op::SeekEq, [cv, kk, 0]));
            let mut sv = scan(cv, to.base);
            load(g, &to.schema, &mut sv, &gp.used[canon]);
        }
        tests(g, &mut sc, &gp.at[k + 1]);
        marks.push(g.here());
        let by = match hop.adj {
            Adj::Key => format!("{}'s key", el.schema.table.name),
            Adj::Index(i) => format!("index {}", el.schema.indexes[i].name),
        };
        let arrow = match (hop.along, &el.var) {
            (true, Some(v)) => format!("-[{v} IS {}]->", el.schema.table.name),
            (true, None) => format!("-[{}]->", el.schema.table.name),
            (false, Some(v)) => format!("<-[{v} IS {}]-", el.schema.table.name),
            (false, None) => format!("<-[{}]-", el.schema.table.name),
        };
        let q = match ed.quant {
            Some((lo, hi)) if lo == hi => format!("{{{lo}}}"),
            Some((lo, hi)) => format!("{{{lo},{hi}}}"),
            None => String::new(),
        };
        let fetch = match hop.cv {
            Some(_) => format!(
                ", then seek {} AS {} by its key",
                to.schema.table.name,
                called(hop.to)
            ),
            None => String::new(),
        };
        let all: Vec<&TExpr> = gp.at[k].iter().chain(&gp.at[k + 1]).collect();
        let what = match ed.quant {
            None => "expand".to_string(),
            Some(_) => "walk".to_string(),
        };
        lines.push(PlanLine {
            text: format!(
                "{} {what} {} {arrow}{q} {} by {by}{fetch}{}",
                n + h + 1,
                called(hop.from),
                called(hop.to),
                filter(&all)
            ),
            est: String::new(),
            pc: marks.last().copied(),
        });
        scans.push(sc);
    }
    // The output columns, then the query's conditions on them.
    for (j, e) in gb.cols.iter().enumerate() {
        if let Some(home) = g.home[out_base + j] {
            g.compute(e, home);
        }
    }
    let sc = scans.last_mut().expect("a loop");
    tests(g, sc, &gb.tests);
    if let Some(l) = lines.last_mut() {
        let t: Vec<&TExpr> = gb.tests.iter().collect();
        l.text.push_str(&filter(&t));
    }
    if !gb.tests.is_empty() {
        marks.push(g.here());
    }
    lines
}

/// What each element's columns are called in plan text: `b.name`.
pub fn names(gb: &GraphBound, names: &mut Vec<String>) {
    let end = gb
        .elems
        .iter()
        .map(|e| e.base + e.schema.table.width())
        .max();
    if let Some(end) = end
        && names.len() < end
    {
        names.resize(end, "?".into());
    }
    for e in &gb.elems {
        let Some(v) = &e.var else { continue };
        for c in 0..e.schema.table.width() {
            names[e.base + c] = format!("{v}.{}", e.schema.table.col_name(c));
        }
    }
}

/// The value kept for a graph in `platodb_graph`.
pub fn row(g: &NewGraph) -> Vec<Value> {
    vec![
        Value::Text(g.name.clone()),
        Value::Text(g.definition.clone()),
    ]
}
