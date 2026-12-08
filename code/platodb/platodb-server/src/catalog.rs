//! The part of PostgreSQL's catalog that psql's `\dt` and `\d TABLE`
//! read, answered from platodb's catalog. platodb has no `pg_catalog`
//! schema; psql marks each query it sends for a backslash command with
//! a comment (`/* Get matching relations */`), and the server answers
//! the ones it knows by that comment, with the columns psql 19 reads.
//! Any other query that names `pg_catalog` gets 0A000.

use crate::values::type_name;
use platodb::Database;
use platodb_sql::Table;

/// A result the server makes itself: column names, rows of text.
pub struct Answer {
    pub columns: Vec<&'static str>,
    pub rows: Vec<Vec<Option<String>>>,
}

/// OIDs for the tables and indexes: 16384 (PostgreSQL's first OID for
/// user objects) plus the place of the name in the catalog.
const FIRST_OID: usize = 16384;

struct Rel {
    oid: usize,
    name: String,
    /// For a table, its definition; for an index, its definition too.
    def: String,
    index: bool,
}

fn relations(db: &Database) -> Vec<Rel> {
    let Ok(list) = db.keyspaces() else {
        return Vec::new();
    };
    let mut rels = Vec::new();
    for (i, ks) in list.into_iter().enumerate() {
        let Some(def) = ks.table else { continue };
        // The planner's statistics and other platodb_* keyspaces are
        // platodb's own; column copies and graphs are not relations.
        if ks.name.starts_with("platodb_") {
            continue;
        }
        let index = def.starts_with("CREATE INDEX")
            || def.starts_with("CREATE UNIQUE INDEX");
        if !index && !def.starts_with("CREATE TABLE") {
            continue;
        }
        rels.push(Rel {
            oid: FIRST_OID + i,
            name: ks.name,
            def,
            index,
        });
    }
    rels
}

/// The text between `'^(` and `)$'` (psql's pattern), as a test of a
/// name: `.*` matches anything, other characters stand for themselves.
fn pattern(sql: &str) -> Option<impl Fn(&str) -> bool> {
    let start = sql.find("'^(")? + 3;
    let end = start + sql[start..].find(")$'")?;
    let parts: Vec<String> =
        sql[start..end].split(".*").map(str::to_string).collect();
    Some(move |name: &str| {
        if parts.len() == 1 {
            return name == parts[0];
        }
        let (first, last) = (&parts[0], &parts[parts.len() - 1]);
        let mut rest = match name.strip_prefix(first.as_str()) {
            Some(r) => r,
            None => return false,
        };
        for mid in &parts[1..parts.len() - 1] {
            match rest.find(mid.as_str()) {
                Some(i) => rest = &rest[i + mid.len()..],
                None => return false,
            }
        }
        rest.ends_with(last.as_str())
    })
}

/// The OID in `c.oid = '16384'` (or `attrelid = '16384'`).
fn oid_in(sql: &str) -> Option<usize> {
    let at = sql.find("= '")? + 3;
    let end = at + sql[at..].find('\'')?;
    sql[at..end].parse().ok()
}

/// The table an index is on, and its column list, from its definition:
/// `CREATE INDEX users_city ON users (city)`.
fn index_parts(def: &str) -> (String, String) {
    let on = def.find(" ON ").map_or("", |i| &def[i + 4..]);
    let table = on.split([' ', '(']).next().unwrap_or("").to_string();
    let cols = match (on.find('('), on.rfind(')')) {
        (Some(a), Some(b)) if a < b => on[a + 1..b].to_string(),
        _ => String::new(),
    };
    (table, cols)
}

fn t(b: bool) -> Option<String> {
    Some(if b { "t" } else { "f" }.to_string())
}

fn s(v: &str) -> Option<String> {
    Some(v.to_string())
}

/// psql's query, answered; None if the server does not take it for one
/// of psql's; Some(Err) for a catalog query it cannot answer.
pub fn answer(
    db: &Database,
    sql: &str,
    user: &str,
) -> Option<Result<Answer, String>> {
    let head = sql.trim_start();
    if let Some(title) = head
        .strip_prefix("/* ")
        .and_then(|r| r.split_once(" */").map(|(t, _)| t))
        && title.starts_with("Get ")
    {
        return Some(psql(db, title, sql, user));
    }
    if sql.contains("pg_catalog.") || sql.contains("information_schema.") {
        return Some(Err(
            "platodb has no pg_catalog: only the queries of psql's \\dt, \
             \\di and \\d TABLE are answered"
                .to_string(),
        ));
    }
    None
}

fn psql(
    db: &Database,
    title: &str,
    sql: &str,
    user: &str,
) -> Result<Answer, String> {
    let rels = relations(db);
    let named = |r: &&Rel| pattern(sql).is_none_or(|m| m(&r.name));
    Ok(match title {
        "Get matching relations" => {
            let kinds = sql.find("c.relkind IN (").map_or("", |i| {
                &sql[i..sql[i..].find(')').map_or(i, |j| i + j)]
            });
            let (tables, indexes) =
                (kinds.contains("'r'"), kinds.contains("'i'"));
            let with_table = sql.contains("as \"Table\"");
            let mut rows: Vec<Vec<Option<String>>> = rels
                .iter()
                .filter(named)
                .filter(|r| if r.index { indexes } else { tables })
                .map(|r| {
                    let kind = if r.index { "index" } else { "table" };
                    let mut row =
                        vec![s("public"), s(&r.name), s(kind), s(user)];
                    if with_table {
                        row.push(r.index.then(|| index_parts(&r.def).0));
                    }
                    row
                })
                .collect();
            rows.sort();
            let mut columns = vec!["Schema", "Name", "Type", "Owner"];
            if with_table {
                columns.push("Table");
            }
            Answer { columns, rows }
        }
        "Get matching relations to describe" => Answer {
            columns: vec!["oid", "nspname", "relname"],
            rows: rels
                .iter()
                .filter(named)
                .filter(|r| !r.index)
                .map(|r| vec![s(&r.oid.to_string()), s("public"), s(&r.name)])
                .collect(),
        },
        "Get general information about one relation" => {
            let Some(r) = rels.iter().find(|r| Some(r.oid) == oid_in(sql))
            else {
                return Ok(empty());
            };
            let table = Table::parse(&r.def).map_err(|e| e.msg)?;
            let has_index = !table.rowid
                || rels
                    .iter()
                    .any(|i| i.index && index_parts(&i.def).0 == r.name);
            Answer {
                columns: vec![
                    "relchecks",
                    "relkind",
                    "relhasindex",
                    "relhasrules",
                    "relhastriggers",
                    "relrowsecurity",
                    "relforcerowsecurity",
                    "relhasoids",
                    "relispartition",
                    "?column?",
                    "reltablespace",
                    "reloftype",
                    "relpersistence",
                    "relreplident",
                    "amname",
                ],
                rows: vec![vec![
                    s("0"),
                    s("r"),
                    t(has_index),
                    t(false),
                    t(false),
                    t(false),
                    t(false),
                    t(false),
                    t(false),
                    s(""),
                    s("0"),
                    s(""),
                    s("p"),
                    s("d"),
                    s("heap"),
                ]],
            }
        }
        "Get per-column information for one relation" => {
            if sql.contains("attstorage") {
                return Err("\\d+ is not answered by platodb: use \\d".into());
            }
            let Some(r) = rels.iter().find(|r| Some(r.oid) == oid_in(sql))
            else {
                return Ok(empty());
            };
            let table = Table::parse(&r.def).map_err(|e| e.msg)?;
            Answer {
                columns: vec![
                    "attname",
                    "format_type",
                    "pg_get_expr",
                    "attnotnull",
                    "attcollation",
                    "attidentity",
                    "attgenerated",
                ],
                rows: table.columns[..table.visible()]
                    .iter()
                    .map(|c| {
                        vec![
                            s(&c.name),
                            s(type_name(c.ty)),
                            None,
                            t(c.not_null),
                            None,
                            s(""),
                            s(""),
                        ]
                    })
                    .collect(),
            }
        }
        "Get indexes for this table" => {
            let Some(r) = rels.iter().find(|r| Some(r.oid) == oid_in(sql))
            else {
                return Ok(empty());
            };
            let table = Table::parse(&r.def).map_err(|e| e.msg)?;
            let mut rows = Vec::new();
            // The table is a tree on its primary key: psql shows that as
            // the index PostgreSQL would have made for it.
            if !table.rowid {
                let cols: Vec<&str> = table
                    .key
                    .iter()
                    .map(|&k| table.columns[k].name.as_str())
                    .collect();
                let cols = cols.join(", ");
                let name = format!("{}_pkey", r.name);
                rows.push(vec![
                    s(&name), t(true), t(true), t(false), t(true),
                    Some(format!(
                        "CREATE UNIQUE INDEX {name} ON public.{} USING btree ({cols})",
                        r.name
                    )),
                    Some(format!("PRIMARY KEY ({cols})")),
                    s("p"), t(false), t(false), t(false), s("0"), t(false),
                ]);
            }
            let mut others: Vec<&Rel> = rels
                .iter()
                .filter(|i| i.index && index_parts(&i.def).0 == r.name)
                .collect();
            others.sort_by(|a, b| a.name.cmp(&b.name));
            for i in others {
                let unique = i.def.starts_with("CREATE UNIQUE");
                let cols = index_parts(&i.def).1;
                rows.push(vec![
                    s(&i.name),
                    t(false),
                    t(unique),
                    t(false),
                    t(true),
                    Some(format!(
                        "CREATE {}INDEX {} ON public.{} USING btree ({cols})",
                        if unique { "UNIQUE " } else { "" },
                        i.name,
                        r.name
                    )),
                    None,
                    None,
                    None,
                    None,
                    t(false),
                    s("0"),
                    None,
                ]);
            }
            Answer {
                columns: vec![
                    "relname",
                    "indisprimary",
                    "indisunique",
                    "indisclustered",
                    "indisvalid",
                    "pg_get_indexdef",
                    "pg_get_constraintdef",
                    "contype",
                    "condeferrable",
                    "condeferred",
                    "indisreplident",
                    "reltablespace",
                    "conperiod",
                ],
                rows,
            }
        }
        // Foreign keys, policies, statistics objects, publications,
        // inheritance: platodb has none of them.
        _ => empty(),
    })
}

fn empty() -> Answer {
    Answer {
        columns: vec!["?column?"],
        rows: Vec::new(),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn psql_patterns() {
        let m = pattern("relname OPERATOR(pg_catalog.~) '^(users)$' COLLATE")
            .unwrap();
        assert!(m("users") && !m("users_city"));
        let m = pattern("'^(pgbench_.*)$'").unwrap();
        assert!(m("pgbench_accounts") && !m("users"));
        assert!(pattern("no pattern").is_none());
    }

    #[test]
    fn index_definitions() {
        assert_eq!(
            index_parts("CREATE INDEX users_city ON users (city)"),
            ("users".into(), "city".into())
        );
    }
}
