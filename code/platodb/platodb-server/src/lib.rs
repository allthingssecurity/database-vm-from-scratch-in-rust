//! Chapter 22: platodb as a server that speaks version 3 of PostgreSQL's
//! wire protocol, so that psql, pgbench and PostgreSQL's drivers connect
//! to it. One thread per connection; each opens the database file for
//! itself, as a separate connection (chapter 7's locks keep them apart,
//! with one writer at a time and readers on snapshots), and its session
//! may hold a transaction open across round trips (BEGIN ... COMMIT).
//!
//! What is implemented: protocol 3.0 to 3.2; trust authentication (no
//! password: whoever reaches the port is in, which is why the server
//! listens on 127.0.0.1 unless told otherwise); no TLS (an SSLRequest is
//! answered `N`); the simple query protocol, with implicit transactions
//! for several statements; the extended protocol (Parse, Bind, Describe,
//! Execute with a row limit, Close, Sync, Flush), with parameter types
//! inferred by the compiler and arguments and results in text or binary;
//! the catalog queries of psql's `\dt`, `\di` and `\d TABLE`. Not
//! implemented: passwords, TLS, cancel requests, COPY, LISTEN/NOTIFY,
//! function calls, `pg_catalog` beyond psql's three commands.
// Chapter 25: no unsafe code here, and the compiler keeps it so.
#![forbid(unsafe_code)]

mod catalog;
mod session;
pub mod values;
pub mod wire;

use platodb::Database;
use std::io::{self, Write};
use std::net::TcpListener;
use std::sync::Arc;
use std::sync::atomic::{AtomicUsize, Ordering};

/// What the server needs: how a connection opens the database, and how
/// many connections may be open at once.
pub struct Server {
    pub open: Box<dyn Fn() -> Result<Database, String> + Send + Sync>,
    pub max_connections: usize,
}

/// PLATODB_TRACE=wire: every message a client sends, and every
/// CommandComplete and ErrorResponse the server sends, on stderr.
pub fn trace(line: impl FnOnce() -> String) {
    if traced("wire") {
        eprintln!("{}", line());
    }
}

/// PLATODB_TRACE=sessions (or wire): a line as each session starts and
/// one as it ends, with its WAL's counts.
pub fn trace_session(line: impl FnOnce() -> String) {
    if traced("wire") || traced("sessions") {
        eprintln!("{}", line());
    }
}

fn traced(what: &str) -> bool {
    static ON: std::sync::OnceLock<String> = std::sync::OnceLock::new();
    ON.get_or_init(|| std::env::var("PLATODB_TRACE").unwrap_or_default())
        .split(',')
        .any(|t| t == what)
}

/// Accepts connections until the listener fails; each runs on a thread
/// of its own.
pub fn serve(listener: TcpListener, server: Server) -> io::Result<()> {
    let server = Arc::new(server);
    let live = Arc::new(AtomicUsize::new(0));
    let mut next = 0u32;
    for stream in listener.incoming() {
        let mut stream = match stream {
            Ok(s) => s,
            Err(e) => {
                eprintln!("platodb serve: accept: {e}");
                continue;
            }
        };
        next = next.wrapping_add(1).max(1);
        let id = next;
        if live.fetch_add(1, Ordering::SeqCst) >= server.max_connections {
            live.fetch_sub(1, Ordering::SeqCst);
            // PostgreSQL's answer when max_connections is reached.
            let mut out = wire::Out::default();
            let at = out.begin(b'E');
            for (t, v) in [
                (b'S', "FATAL"),
                (b'V', "FATAL"),
                (b'C', "53300"),
                (b'M', "sorry, too many clients already"),
            ] {
                out.buf.push(t);
                out.str(v);
            }
            out.buf.push(0);
            out.end(at);
            let _ = stream.write_all(&out.buf);
            continue;
        }
        let (server, mine) = (Arc::clone(&server), Arc::clone(&live));
        let spawned = std::thread::Builder::new()
            .name(format!("session {id}"))
            .spawn(move || {
                if let Err(e) = session::run(stream, &server, id) {
                    trace(|| format!("s{id}: {e}"));
                }
                mine.fetch_sub(1, Ordering::SeqCst);
            });
        if let Err(e) = spawned {
            live.fetch_sub(1, Ordering::SeqCst);
            eprintln!("platodb serve: no thread for a connection: {e}");
        }
    }
    Ok(())
}
