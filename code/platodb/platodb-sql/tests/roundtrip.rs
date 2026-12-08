//! The parser checked against its own printer (chapter 13). Random
//! statements are printed and parsed back; the tree must come back the
//! same. Then the printed text is damaged at random: the parser must
//! answer with a statement or an error, never a panic, and every program
//! the front end then compiles must pass the verifier.
use platodb_sql::ast::*;
use platodb_sql::{Compiled, Lookup, compile, parse};
use platodb_vm::VerifiedProgram;

/// SplitMix64: a seeded generator, so a failure can be run again.
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9e37_79b9_7f4a_7c15);
        let mut z = self.0;
        z = (z ^ (z >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
        z ^ (z >> 31)
    }
    fn below(&mut self, n: usize) -> usize {
        (self.next() % n as u64) as usize
    }
    fn pick<'a, T>(&mut self, xs: &'a [T]) -> &'a T {
        &xs[self.below(xs.len())]
    }
}

const P: Pos = Pos(0);
const NAMES: &[&str] = &[
    "id",
    "name",
    "city",
    "joined",
    "users",
    "u",
    "x1",
    "_t",
    "Mixed",
    "select",
    "two words",
    "q\"uote",
    "ünï",
];
const TYPES: &[&str] = &[
    "int",
    "bigint",
    "text",
    "double precision",
    "bool",
    "timestamp",
];

fn ident(r: &mut Rng) -> Ident {
    Ident {
        name: r.pick(NAMES).to_string(),
        pos: P,
    }
}

fn ty(r: &mut Rng) -> TypeName {
    TypeName {
        name: r.pick(TYPES).to_string(),
        pos: P,
    }
}

fn expr(r: &mut Rng, depth: u32) -> Expr {
    let leaf = depth == 0 || r.below(3) == 0;
    let k = if leaf { r.below(10) } else { 10 + r.below(8) };
    let sub = |r: &mut Rng| Box::new(expr(r, depth - 1));
    let kind = match k {
        0 => Kind::Null,
        1 => Kind::Bool(r.below(2) == 0),
        2 => Kind::Int(match r.below(4) {
            0 => i64::MIN,
            1 => -(r.below(1000) as i64),
            _ => r.next() as i64 >> r.below(63),
        }),
        3 => Kind::Float(F64(match r.below(4) {
            0 => -0.0,
            1 => f64::from_bits(r.next()) % 1e300,
            _ => r.below(100_000) as f64 / 64.0,
        }))
        .float_or_zero(),
        4 => Kind::Str(r.pick(&["", "Pune", "it's", "a\nb", "ü"]).to_string()),
        5 => Kind::Bytes((0..r.below(4)).map(|_| r.next() as u8).collect()),
        6 => Kind::Param(1 + r.below(3) as u32),
        7 => Kind::Typed(
            TypeName {
                name: "timestamp".into(),
                pos: P,
            },
            "2026-12-02 00:00:00".into(),
        ),
        8 => {
            let q = (r.below(3) == 0).then(|| ident(r));
            Kind::Column(q, ident(r))
        }
        9 => Kind::CountStar,
        10 => {
            let op = *r.pick(&[UnOp::Neg, UnOp::Plus, UnOp::Not]);
            Kind::Unary(op, sub(r))
        }
        11 | 12 => {
            use BinOp::*;
            let ops = [
                Or, And, Eq, Ne, Lt, Le, Gt, Ge, Add, Sub, Mul, Div, Rem,
                Concat,
            ];
            Kind::Binary(*r.pick(&ops), sub(r), sub(r))
        }
        13 => match r.below(2) {
            0 => Kind::IsNull(sub(r), r.below(2) == 0),
            _ => Kind::IsDistinct(sub(r), sub(r), r.below(2) == 0),
        },
        14 => Kind::Cast(sub(r), ty(r), r.below(2) == 0),
        15 => Kind::Between(sub(r), sub(r), sub(r), r.below(2) == 0),
        16 => match r.below(2) {
            0 => {
                let n = 1 + r.below(3);
                let list = (0..n).map(|_| *sub(r)).collect();
                Kind::In(sub(r), list, r.below(2) == 0)
            }
            _ => Kind::Like(sub(r), sub(r), r.below(2) == 0),
        },
        _ => {
            let n = r.below(3);
            Kind::Call(ident(r), (0..n).map(|_| *sub(r)).collect())
        }
    };
    Expr { kind, pos: P }
}

trait FloatOrZero {
    fn float_or_zero(self) -> Kind;
}

impl FloatOrZero for Kind {
    /// NaN and the infinities have no literal in SQL.
    fn float_or_zero(self) -> Kind {
        match self {
            Kind::Float(F64(x)) if !x.is_finite() => Kind::Float(F64(0.0)),
            k => k,
        }
    }
}

fn statement(r: &mut Rng) -> Stmt {
    let s = match r.below(4) {
        0 => {
            let n = 1 + r.below(4);
            let columns: Vec<ColumnDef> = (0..n)
                .map(|_| ColumnDef {
                    name: ident(r),
                    ty: ty(r),
                    primary_key: r.below(4) == 0,
                    not_null: r.below(4) == 0,
                })
                .collect();
            let key = (r.below(2) == 0)
                .then(|| (0..1 + r.below(2)).map(|_| ident(r)).collect());
            Stmt::CreateTable(CreateTable {
                name: ident(r),
                columns,
                key,
                layout: None,
            })
        }
        1 => {
            let width = 1 + r.below(3);
            let columns = match r.below(2) {
                0 => Vec::new(),
                _ => (0..width).map(|_| ident(r)).collect(),
            };
            let rows = (0..1 + r.below(3))
                .map(|_| (0..width).map(|_| expr(r, 3)).collect())
                .collect();
            Stmt::Insert(Insert {
                table: ident(r),
                columns,
                rows,
                query: None,
            })
        }
        _ => {
            let items = (0..1 + r.below(3))
                .map(|_| match r.below(6) {
                    0 => Item::Star(P),
                    _ => Item::Expr {
                        expr: expr(r, 4),
                        alias: (r.below(3) == 0).then(|| ident(r)),
                    },
                })
                .collect();
            // Chapter 15: up to three tables, joined each way there is.
            let n = if r.below(4) == 0 { 0 } else { 1 + r.below(3) };
            let from = (0..n)
                .map(|i| FromItem {
                    table: TableRef {
                        name: ident(r),
                        alias: (r.below(3) == 0).then(|| ident(r)),
                        json: None,
                        graph: None,
                        series: None,
                    },
                    join: match (i, r.below(3)) {
                        (0, _) => Join::First,
                        (_, 0) => Join::Comma,
                        (_, 1) => Join::Cross,
                        _ => Join::On(expr(r, 3)),
                    },
                })
                .collect();
            let filter = (r.below(2) == 0).then(|| expr(r, 5));
            Stmt::Select(Select {
                items,
                from,
                filter,
                group: Vec::new(),
                having: None,
                order: Vec::new(),
                limit: None,
                offset: None,
            })
        }
    };
    match r.below(16) {
        0 | 1 => Stmt::Explain(Box::new(s)),
        2 => Stmt::ExplainPlan(Box::new(s), false),
        3 => Stmt::ExplainPlan(Box::new(s), true),
        4 => Stmt::Analyze((r.below(2) == 0).then(|| ident(r))),
        _ => s,
    }
}

#[test]
fn printed_statements_parse_back_to_the_same_tree() {
    let mut r = Rng(13);
    let mut chars = 0;
    for i in 0..10_000 {
        let s = statement(&mut r);
        let text = s.to_string();
        chars += text.len();
        match parse(&text) {
            Ok(back) => assert_eq!(back, s, "case {i}: {text}"),
            Err(e) => panic!("case {i}: {text}\n{e}"),
        }
    }
    println!("10000 statements, {chars} bytes, all parsed back the same");
}

/// A catalog with the chapter's `users` table and one plain keyspace.
fn catalog(name: &str) -> Result<Lookup, platodb_sql::SqlError> {
    Ok(match name {
        "users" => Lookup::Table(
            "CREATE TABLE users (id int, name text, city text, \
             joined timestamp, PRIMARY KEY (id))"
                .into(),
            vec!["CREATE INDEX users_city ON users (city)".into()],
            Vec::new(),
        ),
        "sessions" => Lookup::Keyspace,
        _ => Lookup::Missing,
    })
}

const SEEDS: &[&str] = &[
    "SELECT name FROM users WHERE city = 'Pune'",
    "SELECT * FROM users WHERE id = 7",
    "SELECT u.name, length(u.city) AS n FROM users u WHERE u.id > $1 \
     AND u.joined IS NOT NULL",
    "SELECT id * 2 + 1, -id, id::float / 3.5 FROM users WHERE NOT \
     (city IS DISTINCT FROM 'Lisbon') OR id % 2 = 0",
    "INSERT INTO users VALUES (1, 'Ada', 'Pune', '2026-01-05 10:00:00')",
    "INSERT INTO users (name, id) VALUES ($2, $1), ('x', 3)",
    "CREATE TABLE follows (a int, b int, since timestamp, PRIMARY KEY (a, b))",
    "EXPLAIN SELECT CAST(joined AS int), now() FROM users WHERE id = 1 + 1",
    "SELECT 1 + 2 * 3, 'a' = 'a', NULL IS NULL, X'00ff'",
    "UPDATE users SET name = name || '!', city = NULL WHERE id IN (1, 2)",
    "DELETE FROM users WHERE city LIKE 'P%' AND id BETWEEN 1 AND 9",
    "SELECT city, count(*), max(id) FROM users GROUP BY city \
     HAVING count(*) > 1 ORDER BY 2 DESC, city LIMIT 5 OFFSET 1",
    "CREATE UNIQUE INDEX users_name ON users (name DESC, city)",
    "INSERT INTO users SELECT id + 100, name, city, joined FROM users",
];

/// One random change to the text: a byte removed, repeated, or replaced
/// by a character SQL cares about.
fn damage(r: &mut Rng, s: &str) -> String {
    let mut b: Vec<char> = s.chars().collect();
    for _ in 0..1 + r.below(3) {
        let at = r.below(b.len() + 1);
        let c = *r.pick(&[
            '(', ')', '\'', '"', ',', '-', '*', '/', '=', '<', ':', '$', '1',
            '.', 'e', ' ', ';', 'x', '?', '\\', 'é',
        ]);
        match r.below(3) {
            0 if at < b.len() => {
                b.remove(at);
            }
            1 if at < b.len() => b[at] = c,
            _ => b.insert(at, c),
        }
    }
    b.into_iter().collect()
}

#[test]
fn damaged_text_is_parsed_or_refused_and_programs_verify() {
    let mut r = Rng(1313);
    let (mut parsed, mut refused, mut programs) = (0, 0, 0);
    let mut codes = std::collections::BTreeMap::new();
    for _ in 0..20_000 {
        let seed = *r.pick(SEEDS);
        let text = damage(&mut r, seed);
        match parse(&text) {
            Ok(s) => {
                parsed += 1;
                // What parses prints as text that parses the same.
                assert_eq!(parse(&s.to_string()).as_ref(), Ok(&s), "{text}");
            }
            Err(e) => {
                refused += 1;
                assert!(e.pos.is_some_and(|p| p <= text.len()), "{text}");
            }
        }
        match compile(&text, &mut catalog) {
            Ok(Compiled::Program(p)) => {
                programs += 1;
                if let Err(e) = VerifiedProgram::new(p) {
                    panic!("{text}: the verifier refused: {e}");
                }
            }
            Ok(_) => {}
            Err(e) => *codes.entry(e.code).or_insert(0) += 1,
        }
    }
    println!(
        "20000 damaged statements: {parsed} parsed, {refused} refused; \
         {programs} compiled, all verified"
    );
    println!("errors by SQLSTATE: {codes:?}");
}

// Chapter 16: the same two checks for the SQL/JSON syntax, with their
// own seeds, so that the counts above stay chapter 15's.

const PATHS: &[&str] = &[
    "$.a",
    "strict $[*] ? (@ > 1)",
    "$.\"it's\"[last]",
    "lax $.links ? (@.kind == \"git\" && exists (@.url)).url",
];

fn behavior(r: &mut Rng) -> Option<Behavior> {
    match r.below(6) {
        0 => Some(Behavior::Null),
        1 => Some(Behavior::Error),
        2 => Some(Behavior::Default(Box::new(expr(r, 1)))),
        3 => Some(r.pick(&[Behavior::True, Behavior::EmptyArray]).clone()),
        _ => None,
    }
}

fn json_call(r: &mut Rng) -> Expr {
    let func = *r.pick(&[JsonFunc::Value, JsonFunc::Query, JsonFunc::Exists]);
    let wrapper = match func {
        JsonFunc::Query => *r.pick(&[
            Wrapper::Without,
            Wrapper::Conditional,
            Wrapper::Unconditional,
        ]),
        _ => Wrapper::Without,
    };
    let call = JsonCall {
        func,
        doc: expr(r, 2),
        path: Str {
            text: r.pick(PATHS).to_string(),
            pos: P,
        },
        returning: (r.below(2) == 0).then(|| ty(r)),
        wrapper,
        on_empty: behavior(r),
        on_error: behavior(r),
    };
    Expr {
        kind: Kind::Json(Box::new(call)),
        pos: P,
    }
}

fn json_statement(r: &mut Rng) -> Stmt {
    match r.below(5) {
        0 => Stmt::CreateCollection(ident(r)),
        1 => Stmt::CreateIndex(CreateIndex {
            name: ident(r),
            table: ident(r),
            unique: r.below(2) == 0,
            columns: (0..1 + r.below(2))
                .map(|_| (json_call(r), r.below(2) == 0))
                .collect(),
        }),
        _ => {
            let n = 1 + r.below(3);
            let columns = (0..n)
                .map(|_| JtColumn {
                    name: ident(r),
                    kind: match r.below(3) {
                        0 => JtKind::Ordinality,
                        1 => JtKind::Value(
                            ty(r),
                            (r.below(2) == 0).then(|| Str {
                                text: r.pick(PATHS).to_string(),
                                pos: P,
                            }),
                        ),
                        _ => JtKind::Exists(ty(r), None),
                    },
                })
                .collect();
            let jt = JsonTable {
                doc: expr(r, 2),
                path: Str {
                    text: r.pick(PATHS).to_string(),
                    pos: P,
                },
                columns,
            };
            Stmt::Select(Select {
                items: vec![Item::Expr {
                    expr: json_call(r),
                    alias: None,
                }],
                from: vec![
                    FromItem {
                        table: TableRef {
                            name: ident(r),
                            alias: None,
                            json: None,
                            graph: None,
                            series: None,
                        },
                        join: Join::First,
                    },
                    FromItem {
                        table: TableRef {
                            name: Ident {
                                name: "json_table".into(),
                                pos: P,
                            },
                            alias: (r.below(2) == 0).then(|| ident(r)),
                            json: Some(Box::new(jt)),
                            graph: None,
                            series: None,
                        },
                        join: Join::Comma,
                    },
                ],
                filter: (r.below(2) == 0).then(|| json_call(r)),
                group: Vec::new(),
                having: None,
                order: Vec::new(),
                limit: None,
                offset: None,
            })
        }
    }
}

#[test]
fn printed_json_statements_parse_back_to_the_same_tree() {
    let mut r = Rng(16);
    for i in 0..5_000 {
        let s = json_statement(&mut r);
        let text = s.to_string();
        match parse(&text) {
            Ok(back) => assert_eq!(back, s, "case {i}: {text}"),
            Err(e) => panic!("case {i}: {text}\n{e}"),
        }
    }
}

fn json_catalog(name: &str) -> Result<Lookup, platodb_sql::SqlError> {
    Ok(match name {
        "profiles" => Lookup::Table(
            "CREATE TABLE profiles (id int, doc json NOT NULL, \
             PRIMARY KEY (id))"
                .into(),
            vec![
                "CREATE INDEX profiles_city ON profiles \
                 (JSON_VALUE(doc, '$.city'))"
                    .into(),
            ],
            Vec::new(),
        ),
        n => return catalog(n),
    })
}

const JSON_SEEDS: &[&str] = &[
    "SELECT id FROM profiles WHERE JSON_VALUE(doc, '$.city') = 'Pune'",
    "SELECT JSON_VALUE(doc, 'strict $.age' RETURNING int DEFAULT -1 ON \
     EMPTY ERROR ON ERROR), JSON_QUERY(doc, '$.tags[*]' WITH CONDITIONAL \
     WRAPPER) FROM profiles WHERE id = $1",
    "SELECT p.id, jt.n, jt.kind FROM profiles p, JSON_TABLE(p.doc, \
     '$.links[*] ? (@.kind != \"blog\")' COLUMNS (n FOR ORDINALITY, kind \
     text PATH '$.kind', ok bool EXISTS PATH '$.url')) AS jt WHERE \
     jt.kind = 'git'",
    "UPDATE profiles SET doc = '{\"city\": \"Lima\"}' WHERE \
     JSON_EXISTS(doc, '$.links[0]')",
    "DELETE FROM profiles WHERE JSON_VALUE(doc, '$.city') = 'Oslo'",
    "INSERT INTO profiles VALUES (1, JSON '{\"a\": [1, 2.5]}')",
    "CREATE INDEX p_age ON profiles (JSON_VALUE(doc, '$.age' RETURNING \
     int) DESC, id)",
    "CREATE COLLECTION notes",
    "SELECT u.name FROM users u, profiles p WHERE JSON_VALUE(p.doc, \
     '$.name') = u.name",
];

#[test]
fn damaged_json_text_is_parsed_or_refused_and_programs_verify() {
    let mut r = Rng(1616);
    let mut programs = 0;
    for _ in 0..10_000 {
        let seed = *r.pick(JSON_SEEDS);
        let text = damage(&mut r, seed);
        if let Ok(s) = parse(&text) {
            assert_eq!(parse(&s.to_string()).as_ref(), Ok(&s), "{text}");
        }
        if let Ok(Compiled::Program(p)) = compile(&text, &mut json_catalog) {
            programs += 1;
            if let Err(e) = VerifiedProgram::new(p) {
                panic!("{text}: the verifier refused: {e}");
            }
        }
    }
    println!("10000 damaged SQL/JSON statements: {programs} compiled");
}

// Chapter 17: property graphs and GRAPH_TABLE, with their own seeds so
// that the counts above stay as they were.

fn pattern(r: &mut Rng, var: bool) -> Pattern {
    Pattern {
        var: var.then(|| ident(r)).filter(|v| v.name != "select"),
        label: (r.below(2) == 0).then(|| ident(r)),
        filter: (var && r.below(3) == 0).then(|| expr(r, 2)),
    }
}

fn graph_statement(r: &mut Rng) -> Stmt {
    match r.below(4) {
        0 => {
            let edges = (0..1 + r.below(2))
                .map(|_| (ident(r), ident(r), ident(r)))
                .collect();
            Stmt::CreateGraph(CreateGraph {
                name: ident(r),
                form: GraphForm::Short(edges),
            })
        }
        1 => {
            let key = |r: &mut Rng| {
                (r.below(2) == 0)
                    .then(|| (0..1 + r.below(2)).map(|_| ident(r)).collect())
            };
            let vertices = (0..1 + r.below(2))
                .map(|_| VertexTable {
                    table: ident(r),
                    key: key(r),
                })
                .collect();
            let edges = (0..1 + r.below(2))
                .map(|_| EdgeTable {
                    table: ident(r),
                    key: key(r),
                    source: (vec![ident(r)], ident(r), vec![ident(r)]),
                    destination: (vec![ident(r)], ident(r), vec![ident(r)]),
                })
                .collect();
            Stmt::CreateGraph(CreateGraph {
                name: ident(r),
                form: GraphForm::Full { vertices, edges },
            })
        }
        2 => Stmt::DropGraph(ident(r)),
        _ => {
            let named = r.below(4) > 0;
            let mut path = vec![Element::Vertex(pattern(r, named))];
            for _ in 0..r.below(3) {
                let quant = (r.below(3) == 0).then(|| {
                    let lo = r.below(3) as u32;
                    (lo, lo + r.below(3) as u32)
                });
                let p = if quant.is_some() {
                    Pattern {
                        var: None,
                        label: (r.below(2) == 0).then(|| ident(r)),
                        filter: None,
                    }
                } else {
                    let named = r.below(2) == 0;
                    pattern(r, named)
                };
                let right = r.below(2) == 0;
                path.push(Element::Edge(p, right, quant));
                let named = r.below(4) > 0;
                path.push(Element::Vertex(pattern(r, named)));
            }
            let columns = (0..1 + r.below(3))
                .map(|_| (expr(r, 2), (r.below(2) == 0).then(|| ident(r))))
                .collect();
            let gt = GraphTable {
                graph: ident(r),
                path,
                filter: (r.below(3) == 0).then(|| expr(r, 2)),
                columns,
            };
            Stmt::Select(Select {
                items: vec![Item::Star(P)],
                from: vec![FromItem {
                    table: TableRef {
                        name: Ident {
                            name: "graph_table".into(),
                            pos: P,
                        },
                        alias: (r.below(2) == 0).then(|| ident(r)),
                        json: None,
                        graph: Some(Box::new(gt)),
                        series: None,
                    },
                    join: Join::First,
                }],
                filter: (r.below(2) == 0).then(|| expr(r, 2)),
                group: Vec::new(),
                having: None,
                order: Vec::new(),
                limit: None,
                offset: None,
            })
        }
    }
}

#[test]
fn printed_graph_statements_parse_back_to_the_same_tree() {
    let mut r = Rng(17);
    for i in 0..5_000 {
        let s = graph_statement(&mut r);
        let text = s.to_string();
        match parse(&text) {
            Ok(back) => assert_eq!(back, s, "case {i}: {text}"),
            Err(e) => panic!("case {i}: {text}\n{e}"),
        }
    }
}

fn graph_catalog(name: &str) -> Result<Lookup, platodb_sql::SqlError> {
    Ok(match name {
        "follows" => Lookup::Table(
            "CREATE TABLE follows (src int, dst int, since timestamp, \
             PRIMARY KEY (src, dst))"
                .into(),
            vec!["CREATE INDEX follows_dst ON follows (dst)".into()],
            Vec::new(),
        ),
        "social" => Lookup::Graph(
            "CREATE PROPERTY GRAPH social VERTEX TABLES (users KEY (id)) \
             EDGE TABLES (follows KEY (src, dst) SOURCE KEY (src) \
             REFERENCES users (id) DESTINATION KEY (dst) REFERENCES users \
             (id))"
                .into(),
        ),
        n => return catalog(n),
    })
}

const GRAPH_SEEDS: &[&str] = &[
    "SELECT * FROM GRAPH_TABLE (social MATCH (a IS users WHERE a.id = 1)\
     -[e IS follows]->(b IS users) COLUMNS (a.name, e.since, b.name AS n))",
    "SELECT * FROM GRAPH_TABLE (social MATCH (a WHERE a.id = $1)<-[e]-(b) \
     WHERE b.city = 'Pune' COLUMNS (b.id))",
    "SELECT n, count(*) FROM GRAPH_TABLE (social MATCH (a WHERE a.id = 7)\
     -[IS follows]->{1,3}(b) COLUMNS (b.id AS n)) g GROUP BY n",
    "SELECT * FROM GRAPH_TABLE (social MATCH (a)->(b)->(c)->(a) COLUMNS \
     (a.id, b.id AS b, c.id AS c)) WHERE id < 9",
    "SELECT u.name FROM users u, GRAPH_TABLE (social MATCH (a)<-{2}(b) \
     COLUMNS (a.id AS a, b.id AS b)) g WHERE g.a = u.id",
    "CREATE GRAPH social2 EDGE follows FROM users TO users",
    "CREATE PROPERTY GRAPH g VERTEX TABLES (users KEY (id)) EDGE TABLES \
     (follows SOURCE KEY (src) REFERENCES users (id) DESTINATION KEY (dst) \
     REFERENCES users (id))",
    "DROP PROPERTY GRAPH social",
];

#[test]
fn damaged_graph_text_is_parsed_or_refused_and_programs_verify() {
    let mut r = Rng(1717);
    let mut programs = 0;
    for _ in 0..10_000 {
        let seed = *r.pick(GRAPH_SEEDS);
        let text = damage(&mut r, seed);
        if let Ok(s) = parse(&text) {
            assert_eq!(parse(&s.to_string()).as_ref(), Ok(&s), "{text}");
        }
        if let Ok(Compiled::Program(p)) = compile(&text, &mut graph_catalog) {
            programs += 1;
            if let Err(e) = VerifiedProgram::new(p) {
                panic!("{text}: the verifier refused: {e}");
            }
        }
    }
    println!("10000 damaged graph statements: {programs} compiled");
}
