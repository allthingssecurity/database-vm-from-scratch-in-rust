//! One client connection: the startup exchange, then the simple and the
//! extended query protocols (PostgreSQL's "Message Flow"), on one
//! `Database` of its own, opened by this connection's thread.

use crate::catalog::{self, Answer};
use crate::values::{self, type_len, type_oid};
use crate::wire::{self, Fields, Out};
use crate::{Server, trace, trace_session};
use platodb::{Block, Database, Error, Source, Statement, Type, Value};
use platodb_sql::ast::{Stmt, TxnStmt};
use std::collections::HashMap;
use std::io::{self, BufReader, Write};
use std::net::TcpStream;

/// Protocol 3.0's code in the startup packet, and the special requests.
const PROTOCOL_3: i32 = 3 << 16;
const SSL_REQUEST: i32 = 80877103;
const GSSENC_REQUEST: i32 = 80877104;
const CANCEL_REQUEST: i32 = 80877102;
/// The newest minor version of protocol 3 we speak: 3.2 (PostgreSQL 18).
const NEWEST_MINOR: i32 = 2;

/// Results go out when this much is buffered, not only at the end.
const FLUSH_AT: usize = 64 << 10;

/// An error as the client sees it: SQLSTATE, message, and a position in
/// the statement's text (characters from 1) for a SQL error.
struct Failure {
    code: &'static str,
    msg: String,
    pos: Option<usize>,
}

impl Failure {
    fn new(code: &'static str, msg: impl Into<String>) -> Failure {
        Failure {
            code,
            msg: msg.into(),
            pos: None,
        }
    }

    fn of(e: &Error, sql: &str) -> Failure {
        let (code, msg, pos) = match e {
            Error::Store(s) => (s.sqlstate(), s.to_string(), None),
            Error::Vm(v) => (v.code, v.msg.clone(), None),
            Error::Rejected(r) => (Some(r.code), r.to_string(), None),
            Error::Sql(s) => (Some(s.code), s.msg.clone(), s.pos),
            Error::Usage(m) => (None, m.clone(), None),
        };
        Failure {
            // XX000, internal_error: what PostgreSQL reports for an error
            // that has no other code.
            code: code.unwrap_or("XX000"),
            msg,
            pos: pos.map(|p| sql[..p.min(sql.len())].chars().count() + 1),
        }
    }
}

impl From<io::Error> for Failure {
    fn from(e: io::Error) -> Failure {
        Failure::new("08P01", e.to_string())
    }
}

/// What a statement is, for its CommandComplete tag.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Kind {
    Select,
    Insert,
    Update,
    Delete,
    Explain,
    /// BEGIN, COMMIT, ROLLBACK: the tag is what the database says it did.
    Txn,
    Tag(&'static str),
}

fn kind(sql: &str) -> Kind {
    match platodb_sql::parse(sql) {
        Ok(Stmt::Select(_)) => Kind::Select,
        Ok(Stmt::Insert(_)) => Kind::Insert,
        Ok(Stmt::Update(_)) => Kind::Update,
        Ok(Stmt::Delete(_)) => Kind::Delete,
        Ok(Stmt::Explain(_) | Stmt::ExplainPlan(..)) => Kind::Explain,
        Ok(Stmt::Txn(_)) => Kind::Txn,
        Ok(Stmt::CreateTable(_) | Stmt::CreateCollection(_)) => {
            Kind::Tag("CREATE TABLE")
        }
        Ok(Stmt::CreateIndex(_)) => Kind::Tag("CREATE INDEX"),
        Ok(Stmt::Drop(_, true, _)) => Kind::Tag("DROP INDEX"),
        Ok(Stmt::Drop(..)) => Kind::Tag("DROP TABLE"),
        Ok(Stmt::CreateGraph(_)) => Kind::Tag("CREATE PROPERTY GRAPH"),
        Ok(Stmt::DropGraph(_)) => Kind::Tag("DROP PROPERTY GRAPH"),
        Ok(Stmt::Analyze(_)) => Kind::Tag("ANALYZE"),
        Ok(Stmt::Truncate(_)) => Kind::Tag("TRUNCATE TABLE"),
        Ok(Stmt::SetLayout(..) | Stmt::AddPrimaryKey(..)) => {
            Kind::Tag("ALTER TABLE")
        }
        // It fails to prepare, with the parser's error.
        Err(_) => Kind::Tag("SELECT"),
    }
}

/// A prepared statement (Parse): its text, and the platodb statement it
/// compiled to, or the server's own answer for a psql catalog query.
struct Prepared<'db> {
    sql: String,
    kind: Kind,
    body: Prep<'db>,
    /// The types the client declared in Parse, 0 where it left the type
    /// to the server.
    declared: Vec<u32>,
}

enum Prep<'db> {
    Empty,
    Canned(Answer),
    Stmt(Box<Statement<'db>>),
}

/// A portal (Bind): the statement it runs, the formats of the result
/// columns, and how far an Execute with a row limit got.
struct Portal {
    stmt: String,
    formats: Vec<i16>,
    sent: u64,
    started: bool,
}

pub struct Session<'db> {
    db: &'db Database,
    id: u32,
    user: String,
    out: Out,
    stmts: HashMap<String, Prepared<'db>>,
    portals: HashMap<String, Portal>,
    /// After an error in the extended protocol, every message up to the
    /// next Sync is read and dropped.
    skipping: bool,
}

/// Runs one connection to its end. The database is opened here, after
/// the startup exchange, so a client that only asks for SSL costs
/// nothing.
pub fn run(stream: TcpStream, server: &Server, id: u32) -> io::Result<()> {
    stream.set_nodelay(true)?;
    let mut input = BufReader::new(stream.try_clone()?);
    let mut output = stream;
    let mut out = Out::default();
    let Some((user, database, minor)) =
        startup(&mut input, &mut output, &mut out)?
    else {
        return Ok(());
    };
    let db = match (server.open)() {
        Ok(db) => db,
        Err(e) => {
            fatal(
                &mut out,
                "58030",
                &format!("could not open the database: {e}"),
            );
            return output.write_all(&out.buf);
        }
    };
    trace_session(|| {
        format!("s{id}: user {user}, database {database}, protocol 3.{minor}")
    });
    let mut s = Session {
        db: &db,
        id,
        user,
        out,
        stmts: HashMap::new(),
        portals: HashMap::new(),
        skipping: false,
    };
    s.greet(minor);
    output.write_all(&s.out.buf)?;
    s.out.buf.clear();
    let r = s.serve(&mut input, &mut output);
    drop(s);
    // A connection that ends inside a transaction block rolls it back,
    // as PostgreSQL's backend does when its client goes away.
    if db.block() != Block::None {
        let _ = db.transaction(TxnStmt::Rollback);
    }
    let w = db.wal_stats();
    let _ = db.close();
    trace_session(|| {
        format!(
            "s{id}: closed; its WAL: {} commits, {} synced by another \
             session's sync, {} syncs",
            w.commits, w.shared, w.syncs
        )
    });
    r
}

/// The startup packet, after any number of SSL and GSS requests (we say
/// no to both). Returns the user, the database name and the minor
/// version, or None if the connection carried a cancel request or
/// ended.
fn startup(
    input: &mut impl io::Read,
    output: &mut impl Write,
    out: &mut Out,
) -> io::Result<Option<(String, String, i32)>> {
    loop {
        let Some(body) = wire::startup(input)? else {
            return Ok(None);
        };
        let mut f = Fields::new(&body);
        let code = f.i32()?;
        match code {
            SSL_REQUEST | GSSENC_REQUEST => {
                output.write_all(b"N")?;
                continue;
            }
            // Cancelling a running statement is not implemented: the
            // request is read and the connection closed, as PostgreSQL
            // does with a key it does not know.
            CANCEL_REQUEST => return Ok(None),
            _ => {}
        }
        let (major, minor) = (code >> 16, code & 0xffff);
        if major != 3 {
            fatal(
                out,
                "0A000",
                &format!(
                    "unsupported frontend protocol {major}.{minor}: server \
                     supports 3.0 to 3.{NEWEST_MINOR}"
                ),
            );
            output.write_all(&out.buf)?;
            return Ok(None);
        }
        let (mut user, mut database) = (String::new(), String::new());
        let mut unknown = Vec::new();
        loop {
            let name = f.str()?;
            if name.is_empty() {
                break;
            }
            let value = f.str()?;
            match name.as_str() {
                "user" => user = value,
                "database" => database = value,
                n if n.starts_with("_pq_.") => unknown.push(name),
                _ => {}
            }
        }
        if database.is_empty() {
            database = user.clone();
        }
        if minor > NEWEST_MINOR || !unknown.is_empty() {
            // NegotiateProtocolVersion: the newest minor version we
            // speak, and the protocol options we do not know.
            let at = out.begin(b'v');
            out.i32(minor.min(NEWEST_MINOR));
            out.i32(unknown.len() as i32);
            for u in &unknown {
                out.str(u);
            }
            out.end(at);
        }
        debug_assert_eq!(code & !0xffff, PROTOCOL_3);
        return Ok(Some((user, database, minor.min(NEWEST_MINOR))));
    }
}

fn fatal(out: &mut Out, code: &str, msg: &str) {
    let at = out.begin(b'E');
    for (t, v) in [(b'S', "FATAL"), (b'V', "FATAL"), (b'C', code), (b'M', msg)]
    {
        out.buf.push(t);
        out.str(v);
    }
    out.buf.push(0);
    out.end(at);
}

/// A random number for BackendKeyData, from the standard library's
/// randomly keyed hasher.
fn random() -> u64 {
    use std::hash::{BuildHasher, Hasher};
    let mut h = std::collections::hash_map::RandomState::new().build_hasher();
    h.write_u64(0);
    h.finish()
}

impl<'db> Session<'db> {
    /// Trust authentication, the parameters a client reads, the key for
    /// cancel requests, and the first ReadyForQuery.
    fn greet(&mut self, minor: i32) {
        let at = self.out.begin(b'R');
        self.out.i32(0); // AuthenticationOk: no password is asked.
        self.out.end(at);
        let version = format!("19.0 (platodb {})", env!("CARGO_PKG_VERSION"));
        let params = [
            ("server_version", version.as_str()),
            ("server_encoding", "UTF8"),
            ("client_encoding", "UTF8"),
            ("DateStyle", "ISO, MDY"),
            ("IntervalStyle", "postgres"),
            ("TimeZone", "UTC"),
            ("integer_datetimes", "on"),
            ("standard_conforming_strings", "on"),
            ("is_superuser", "on"),
            ("session_authorization", self.user.as_str()),
            ("default_transaction_read_only", "off"),
            ("in_hot_standby", "off"),
            ("application_name", ""),
        ];
        for (k, v) in params {
            let at = self.out.begin(b'S');
            self.out.str(k);
            self.out.str(v);
            self.out.end(at);
        }
        // BackendKeyData: our "process id" (the session number) and a
        // secret key: 4 bytes in protocol 3.0, 32 in 3.2.
        let at = self.out.begin(b'K');
        self.out.i32(self.id as i32);
        let n = if minor >= 2 { 32 } else { 4 };
        let mut key = Vec::new();
        while key.len() < n {
            key.extend_from_slice(&random().to_be_bytes());
        }
        self.out.buf.extend_from_slice(&key[..n]);
        self.out.end(at);
        self.ready();
    }

    /// ReadyForQuery, with the transaction status: idle, in a block, or
    /// in a failed block.
    fn ready(&mut self) {
        let at = self.out.begin(b'Z');
        self.out.buf.push(match self.db.block() {
            Block::None => b'I',
            Block::Open => b'T',
            Block::Failed => b'E',
        });
        self.out.end(at);
    }

    fn serve(
        &mut self,
        input: &mut impl io::Read,
        output: &mut impl Write,
    ) -> io::Result<()> {
        loop {
            let Some((t, body)) = wire::message(input)? else {
                return Ok(());
            };
            trace(|| format!("s{} < {}", self.id, describe(t, &body)));
            if self.skipping && t != b'S' && t != b'X' {
                continue;
            }
            let r = match t {
                b'Q' => self.simple(&body),
                b'P' => self.parse(&body),
                b'B' => self.bind(&body),
                b'D' => self.describe(&body),
                b'E' => self.execute(&body),
                b'C' => self.close(&body),
                b'S' => {
                    self.sync();
                    Ok(())
                }
                b'H' => Ok(()),
                b'X' => return Ok(()),
                b'F' => Err(Failure::new(
                    "0A000",
                    "function calls are not supported by platodb",
                )),
                _ => {
                    fatal(
                        &mut self.out,
                        "08P01",
                        &format!("invalid frontend message type {t}"),
                    );
                    output.write_all(&self.out.buf)?;
                    return Ok(());
                }
            };
            if let Err(f) = r {
                self.error(&f);
                if t != b'Q' {
                    self.skipping = true;
                }
            }
            if matches!(t, b'Q' | b'S' | b'H') || self.out.buf.len() >= FLUSH_AT
            {
                output.write_all(&self.out.buf)?;
                output.flush()?;
                self.out.buf.clear();
            }
        }
    }

    fn error(&mut self, f: &Failure) {
        trace(|| format!("s{} > ErrorResponse {}: {}", self.id, f.code, f.msg));
        let at = self.out.begin(b'E');
        let pos = f.pos.map(|p| p.to_string());
        let mut fields = vec![
            (b'S', "ERROR"),
            (b'V', "ERROR"),
            (b'C', f.code),
            (b'M', f.msg.as_str()),
        ];
        if let Some(p) = &pos {
            fields.push((b'P', p));
        }
        for (t, v) in fields {
            self.out.buf.push(t);
            self.out.str(v);
        }
        self.out.buf.push(0);
        self.out.end(at);
    }

    /// NoticeResponse for each notice the database left: a WARNING with
    /// PostgreSQL's code for BEGIN in a block (25001) or COMMIT outside
    /// one (25P01); a NOTICE for anything else.
    fn notices(&mut self, extra: Vec<String>) {
        let mut all = self.db.take_notices();
        all.extend(extra);
        for n in all {
            let (sev, msg) = match n.strip_prefix("WARNING: ") {
                Some(m) => ("WARNING", m.to_string()),
                None => (
                    "NOTICE",
                    n.strip_prefix("NOTICE: ").unwrap_or(&n).to_string(),
                ),
            };
            let code = match msg.as_str() {
                "there is already a transaction in progress" => "25001",
                "there is no transaction in progress" => "25P01",
                _ => "00000",
            };
            let at = self.out.begin(b'N');
            for (t, v) in [(b'S', sev), (b'V', sev), (b'C', code), (b'M', &msg)]
            {
                self.out.buf.push(t);
                self.out.str(v);
            }
            self.out.buf.push(0);
            self.out.end(at);
        }
    }

    /// Query: the statements of the text, one after another, each with
    /// its own result; an error ends the rest. Several statements with
    /// no BEGIN, COMMIT or ROLLBACK among them run as one transaction,
    /// as in PostgreSQL ("implicit transaction block").
    fn simple(&mut self, body: &[u8]) -> Result<(), Failure> {
        let text = Fields::new(body).str()?;
        // psql's catalog queries are known by their leading comment,
        // which splitting the text into statements would drop.
        if catalog::answer(self.db, &text, &self.user).is_some() {
            let r = self.one(&text);
            if let Err(f) = &r {
                self.error(f);
            }
            self.ready();
            return Ok(());
        }
        let list: Vec<String> = match platodb_sql::split(&text) {
            Ok(l) => l.into_iter().map(|(_, s)| s.to_string()).collect(),
            Err(_) => vec![text.trim().to_string()],
        };
        let list: Vec<String> =
            list.into_iter().filter(|s| !s.trim().is_empty()).collect();
        if list.is_empty() {
            self.out.empty(b'I'); // EmptyQueryResponse
            self.ready();
            return Ok(());
        }
        let implicit = list.len() > 1
            && self.db.block() == Block::None
            && list.iter().all(|s| kind(s) != Kind::Txn);
        if implicit {
            self.db
                .transaction(TxnStmt::Begin)
                .map_err(|e| Failure::of(&e, ""))?;
        }
        let mut result = Ok(());
        for sql in &list {
            if let Err(f) = self.one(sql) {
                result = Err(f);
                break;
            }
        }
        if implicit {
            let end = if result.is_ok() {
                TxnStmt::Commit
            } else {
                TxnStmt::Rollback
            };
            if let Err(e) = self.db.transaction(end)
                && result.is_ok()
            {
                result = Err(Failure::of(&e, ""));
            }
        }
        if let Err(f) = &result {
            self.error(f);
        }
        self.ready();
        Ok(())
    }

    /// One statement of a simple Query: prepared, run to its end, its
    /// rows in text.
    fn one(&mut self, sql: &str) -> Result<(), Failure> {
        if let Some(target) = deallocate(sql) {
            // A session's prepared statements are the server's, not the
            // SQL front end's: psycopg sends DEALLOCATE ALL when it
            // forgets its own.
            match target {
                None => {
                    self.stmts.retain(|n, _| n.is_empty());
                    self.complete("DEALLOCATE ALL");
                }
                Some(name) => {
                    if self.stmts.remove(&name).is_none() {
                        return Err(Failure::new(
                            "26000",
                            format!(
                                "prepared statement \"{name}\" does not exist"
                            ),
                        ));
                    }
                    self.complete("DEALLOCATE");
                }
            }
            return Ok(());
        }
        if let Some(a) = catalog::answer(self.db, sql, &self.user) {
            let a = a.map_err(|m| Failure::new("0A000", m))?;
            self.row_description(&canned_columns(&a), &[]);
            let n = self.canned_rows(&a, &[]);
            self.complete(&format!("SELECT {n}"));
            return Ok(());
        }
        let k = kind(sql);
        let mut st = self
            .db
            .prepare(Source::sql(sql))
            .map_err(|e| Failure::of(&e, sql))?;
        if st.params() > 0 {
            return Err(Failure::new("42P02", "there is no parameter $1"));
        }
        let cols = columns(&st);
        if !cols.is_empty() {
            self.row_description(&cols, &[]);
        }
        let mut sent = 0;
        self.rows(&mut st, k, &[], 0, &mut sent, sql)?;
        Ok(())
    }

    /// Steps the statement, a DataRow per row, up to `max` rows (0: all);
    /// then CommandComplete, or PortalSuspended if it stopped at `max`.
    #[allow(clippy::too_many_arguments)]
    fn rows(
        &mut self,
        st: &mut Statement<'db>,
        k: Kind,
        formats: &[i16],
        max: u64,
        sent: &mut u64,
        sql: &str,
    ) -> Result<(), Failure> {
        let mut here = 0;
        loop {
            if max > 0 && here == max {
                self.out.empty(b's'); // PortalSuspended
                return Ok(());
            }
            let more = st.step();
            if *sent == 0 && here == 0 {
                // The layout policy's notices come with the first step.
                self.notices(Vec::new());
            }
            match more {
                Ok(true) => {}
                Ok(false) => break,
                Err(e) => return Err(Failure::of(&e, sql)),
            }
            let at = self.out.begin(b'D');
            let row = st.row();
            self.out.i16(row.len() as i16);
            for (i, v) in row.iter().enumerate() {
                let bin = format_of(formats, i) == 1;
                match (v, bin) {
                    (Value::Null, _) => self.out.i32(-1),
                    (v, true) => {
                        let b = values::binary(v);
                        self.out.i32(b.len() as i32);
                        self.out.buf.extend_from_slice(&b);
                    }
                    (v, false) => {
                        let s = values::text(v).unwrap_or_default();
                        self.out.i32(s.len() as i32);
                        self.out.buf.extend_from_slice(s.as_bytes());
                    }
                }
            }
            self.out.end(at);
            here += 1;
            *sent += 1;
        }
        // DROP ... IF EXISTS says what it skipped; PostgreSQL says it as
        // a NOTICE.
        let skipped: Vec<String> = st
            .message()
            .map(|m| {
                m.lines()
                    .filter(|l| l.ends_with(", skipping"))
                    .map(str::to_string)
                    .collect()
            })
            .unwrap_or_default();
        self.notices(skipped);
        let written = st.stats().map_or(0, |s| s.written);
        let tag = match k {
            Kind::Select => format!("SELECT {sent}"),
            Kind::Insert => format!("INSERT 0 {written}"),
            Kind::Update => format!("UPDATE {written}"),
            Kind::Delete => format!("DELETE {written}"),
            Kind::Explain => "EXPLAIN".to_string(),
            Kind::Txn => st.message().unwrap_or("BEGIN").to_string(),
            Kind::Tag(t) => t.to_string(),
        };
        self.complete(&tag);
        Ok(())
    }

    fn complete(&mut self, tag: &str) {
        trace(|| format!("s{} > CommandComplete {tag}", self.id));
        let at = self.out.begin(b'C');
        self.out.str(tag);
        self.out.end(at);
    }

    fn row_description(&mut self, cols: &[(String, Type)], formats: &[i16]) {
        let at = self.out.begin(b'T');
        self.out.i16(cols.len() as i16);
        for (i, (name, ty)) in cols.iter().enumerate() {
            self.out.str(name);
            self.out.i32(0); // no table OID
            self.out.i16(0); // no column number
            self.out.i32(type_oid(*ty) as i32);
            self.out.i16(type_len(*ty));
            self.out.i32(-1); // no type modifier
            self.out.i16(format_of(formats, i));
        }
        self.out.end(at);
    }

    fn canned_rows(&mut self, a: &Answer, _formats: &[i16]) -> usize {
        for row in &a.rows {
            let at = self.out.begin(b'D');
            self.out.i16(row.len() as i16);
            for v in row {
                match v {
                    None => self.out.i32(-1),
                    Some(s) => {
                        self.out.i32(s.len() as i32);
                        self.out.buf.extend_from_slice(s.as_bytes());
                    }
                }
            }
            self.out.end(at);
        }
        a.rows.len()
    }

    /// Parse: a statement name, its text, and the types the client
    /// declares for its parameters.
    fn parse(&mut self, body: &[u8]) -> Result<(), Failure> {
        let mut f = Fields::new(body);
        let name = f.str()?;
        let sql = f.str()?;
        let n = f.count()?;
        let declared = (0..n)
            .map(|_| f.i32().map(|o| o as u32))
            .collect::<io::Result<Vec<u32>>>()?;
        if !name.is_empty() && self.stmts.contains_key(&name) {
            return Err(Failure::new(
                "42P05",
                format!("prepared statement \"{name}\" already exists"),
            ));
        }
        let body = if sql.trim().trim_end_matches(';').trim().is_empty() {
            Prep::Empty
        } else if let Some(a) = catalog::answer(self.db, &sql, &self.user) {
            Prep::Canned(a.map_err(|m| Failure::new("0A000", m))?)
        } else {
            // The unnamed statement goes before the next one compiles.
            self.stmts.remove(&name);
            let st = self
                .db
                .prepare(Source::sql(&sql))
                .map_err(|e| Failure::of(&e, &sql))?;
            Prep::Stmt(Box::new(st))
        };
        let k = kind(&sql);
        self.stmts.insert(
            name,
            Prepared {
                sql,
                kind: k,
                body,
                declared,
            },
        );
        self.out.empty(b'1'); // ParseComplete
        Ok(())
    }

    /// Bind: a portal from a statement and its arguments.
    fn bind(&mut self, body: &[u8]) -> Result<(), Failure> {
        let mut f = Fields::new(body);
        let portal = f.str()?;
        let name = f.str()?;
        let nf = f.count()?;
        let arg_formats =
            (0..nf).map(|_| f.i16()).collect::<io::Result<Vec<_>>>()?;
        let na = f.count()?;
        let mut raw = Vec::with_capacity(na);
        for _ in 0..na {
            let len = f.i32()?;
            raw.push(if len < 0 {
                None
            } else {
                Some(f.bytes(len as usize)?.to_vec())
            });
        }
        let nr = f.count()?;
        let formats =
            (0..nr).map(|_| f.i16()).collect::<io::Result<Vec<_>>>()?;
        let p = self.stmts.get_mut(&name).ok_or_else(|| {
            Failure::new(
                "26000",
                format!("prepared statement \"{name}\" does not exist"),
            )
        })?;
        if let Prep::Stmt(st) = &mut p.body {
            let types = param_types(st);
            if raw.len() != types.len() {
                return Err(Failure::new(
                    "08P01",
                    format!(
                        "bind message supplies {} parameters, but prepared \
                         statement \"{name}\" requires {}",
                        raw.len(),
                        types.len()
                    ),
                ));
            }
            let mut args = Vec::with_capacity(raw.len());
            for (i, r) in raw.iter().enumerate() {
                let declared = p.declared.get(i).copied().unwrap_or(0);
                let v = match r {
                    None => Value::Null,
                    Some(b) if format_of(&arg_formats, i) == 1 => {
                        values::from_binary(b, declared, types[i])
                            .map_err(|(c, m)| Failure::new(c, m))?
                    }
                    Some(b) => {
                        let s = std::str::from_utf8(b).map_err(|_| {
                            Failure::new(
                                "22021",
                                "invalid byte sequence for encoding \"UTF8\"",
                            )
                        })?;
                        values::from_text(s, types[i])
                            .map_err(|(c, m)| Failure::new(c, m))?
                    }
                };
                args.push(v);
            }
            st.bind_all(&args).map_err(|e| Failure::of(&e, &p.sql))?;
        }
        self.portals.insert(
            portal,
            Portal {
                stmt: name,
                formats,
                sent: 0,
                started: false,
            },
        );
        self.out.empty(b'2'); // BindComplete
        Ok(())
    }

    /// Describe: of a statement, its parameters' types and its rows'
    /// columns; of a portal, its rows' columns in the formats asked.
    fn describe(&mut self, body: &[u8]) -> Result<(), Failure> {
        let mut f = Fields::new(body);
        let what = f.u8()?;
        let name = f.str()?;
        let (stmt, formats) = if what == b'P' {
            let p = self.portals.get(&name).ok_or_else(|| {
                Failure::new(
                    "34000",
                    format!("portal \"{name}\" does not exist"),
                )
            })?;
            (p.stmt.clone(), p.formats.clone())
        } else {
            (name.clone(), Vec::new())
        };
        let p = self.stmts.get(&stmt).ok_or_else(|| {
            Failure::new(
                "26000",
                format!("prepared statement \"{stmt}\" does not exist"),
            )
        })?;
        let (params, cols) = match &p.body {
            Prep::Empty => (Vec::new(), Vec::new()),
            Prep::Canned(a) => (Vec::new(), canned_columns(a)),
            Prep::Stmt(st) => {
                let types = param_types(st);
                let oids = types
                    .iter()
                    .enumerate()
                    .map(|(i, t)| match p.declared.get(i) {
                        Some(&d) if d != 0 => d,
                        _ => type_oid(*t),
                    })
                    .collect();
                (oids, columns(st))
            }
        };
        if what != b'P' {
            let at = self.out.begin(b't'); // ParameterDescription
            self.out.i16(params.len() as i16);
            for o in params {
                self.out.i32(o as i32);
            }
            self.out.end(at);
        }
        if cols.is_empty() {
            self.out.empty(b'n'); // NoData
        } else {
            self.row_description(&cols, &formats);
        }
        Ok(())
    }

    /// Execute: runs a portal, up to a number of rows (0 for all).
    fn execute(&mut self, body: &[u8]) -> Result<(), Failure> {
        let mut f = Fields::new(body);
        let name = f.str()?;
        let max = f.i32()?.max(0) as u64;
        let mut portal = self.portals.remove(&name).ok_or_else(|| {
            Failure::new("34000", format!("portal \"{name}\" does not exist"))
        })?;
        let mut p = self.stmts.remove(&portal.stmt).ok_or_else(|| {
            Failure::new("26000", "the portal's statement was closed")
        })?;
        let r = match &mut p.body {
            Prep::Empty => {
                self.out.empty(b'I');
                Ok(())
            }
            Prep::Canned(a) => {
                let n = self.canned_rows(a, &portal.formats);
                self.complete(&format!("SELECT {n}"));
                Ok(())
            }
            Prep::Stmt(st) => {
                portal.started = true;
                let mut sent = portal.sent;
                let r = self.rows(
                    st,
                    p.kind,
                    &portal.formats,
                    max,
                    &mut sent,
                    &p.sql,
                );
                portal.sent = sent;
                r
            }
        };
        self.stmts.insert(portal.stmt.clone(), p);
        self.portals.insert(name, portal);
        r
    }

    /// Close: a statement or a portal.
    fn close(&mut self, body: &[u8]) -> Result<(), Failure> {
        let mut f = Fields::new(body);
        let what = f.u8()?;
        let name = f.str()?;
        if what == b'P' {
            self.portals.remove(&name);
        } else {
            self.stmts.remove(&name);
            self.portals.retain(|_, p| p.stmt != name);
        }
        self.out.empty(b'3'); // CloseComplete
        Ok(())
    }

    /// Sync: the end of an extended-protocol exchange. Outside a block,
    /// statements stopped in the middle (a row limit) end here, and the
    /// portals with them.
    fn sync(&mut self) {
        self.skipping = false;
        if self.db.block() == Block::None {
            for p in self.stmts.values_mut() {
                if let Prep::Stmt(st) = &mut p.body {
                    st.reset();
                }
            }
            self.portals.clear();
        }
        self.ready();
    }
}

/// `DEALLOCATE [PREPARE] name` (Some(Some(name))) or `DEALLOCATE ALL`
/// (Some(None)).
fn deallocate(sql: &str) -> Option<Option<String>> {
    let words: Vec<&str> = sql
        .trim()
        .trim_end_matches(';')
        .split_whitespace()
        .collect();
    let words = match words.as_slice() {
        [d, rest @ ..] if d.eq_ignore_ascii_case("deallocate") => rest,
        _ => return None,
    };
    let words = match words {
        [p, rest @ ..] if p.eq_ignore_ascii_case("prepare") => rest,
        w => w,
    };
    match words {
        [w] if w.eq_ignore_ascii_case("all") => Some(None),
        [w] => Some(Some(w.trim_matches('"').to_string())),
        _ => None,
    }
}

fn format_of(formats: &[i16], i: usize) -> i16 {
    match formats.len() {
        0 => 0,
        1 => formats[0],
        _ => formats.get(i).copied().unwrap_or(0),
    }
}

/// The result columns: an EXPLAIN gives one text column of lines.
fn columns(st: &Statement<'_>) -> Vec<(String, Type)> {
    if st.is_explain() {
        return vec![("QUERY PLAN".to_string(), Type::Text)];
    }
    st.columns()
        .iter()
        .map(|c| (c.name.clone(), c.ty))
        .collect()
}

fn canned_columns(a: &Answer) -> Vec<(String, Type)> {
    a.columns
        .iter()
        .map(|c| (c.to_string(), Type::Text))
        .collect()
}

/// The parameters' types: the types of the program's parameter
/// registers, in order (spec 6.6), which the compiler inferred from
/// where each `$n` stands: that is OID-0 inference.
fn param_types(st: &Statement<'_>) -> Vec<Type> {
    if st.is_host() || st.is_explain() {
        return Vec::new();
    }
    st.program()
        .regs
        .iter()
        .filter(|r| r.param)
        .map(|r| r.ty)
        .collect()
}

/// A message, as PLATODB_TRACE=wire prints it.
fn describe(t: u8, body: &[u8]) -> String {
    let mut f = Fields::new(body);
    let s = |f: &mut Fields<'_>| f.str().unwrap_or_default();
    match t {
        b'Q' => format!("Query {:?}", s(&mut f)),
        b'P' => {
            let name = s(&mut f);
            let sql = s(&mut f);
            let n = f.count().unwrap_or(0);
            let oids: Vec<String> =
                (0..n).map(|_| f.i32().unwrap_or(0).to_string()).collect();
            format!("Parse {name:?} {sql:?} types [{}]", oids.join(", "))
        }
        b'B' => {
            let portal = s(&mut f);
            format!("Bind {portal:?} to {:?}", s(&mut f))
        }
        b'D' => {
            let w = f.u8().unwrap_or(b'?') as char;
            format!("Describe {w} {:?}", s(&mut f))
        }
        b'E' => format!("Execute {:?}", s(&mut f)),
        b'C' => "Close".into(),
        b'S' => "Sync".into(),
        b'H' => "Flush".into(),
        b'X' => "Terminate".into(),
        other => format!("message {:?}", other as char),
    }
}
