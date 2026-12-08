//! `platodb serve FILE [--listen ADDR] [--busy-timeout MS]
//! [--max-connections N]` (chapter 22): the database file served over
//! PostgreSQL's wire protocol, so psql, pgbench and PostgreSQL's drivers
//! connect to it. It listens on 127.0.0.1:5433 unless told otherwise:
//! there is no password (trust authentication) and no TLS, so anyone who
//! can reach the port can read and change the file.

use crate::inspect::options;
use crate::vm::System;
use platodb::Database;
use std::net::TcpListener;
use std::path::PathBuf;
use std::time::Duration;

/// How long a session waits for the writer lock before 55P03; a session
/// holds the lock from its first write to its COMMIT.
const BUSY_DEFAULT_MS: u64 = 10_000;

pub fn run(args: &[String]) -> Result<(), String> {
    let usage = "usage: platodb serve FILE [--listen ADDR] \
                 [--busy-timeout MS] [--max-connections N]";
    let mut path = None;
    let mut listen = "127.0.0.1:5433".to_string();
    let mut busy = BUSY_DEFAULT_MS;
    let mut max = 100usize;
    let mut it = args.iter();
    while let Some(a) = it.next() {
        let mut value = || it.next().cloned().ok_or_else(|| usage.to_string());
        match a.as_str() {
            "--listen" => listen = value()?,
            "--busy-timeout" => {
                busy = value()?.parse().map_err(|_| usage.to_string())?
            }
            "--max-connections" => {
                max = value()?.parse().map_err(|_| usage.to_string())?
            }
            _ if path.is_none() && !a.starts_with("--") => {
                path = Some(PathBuf::from(a))
            }
            _ => return Err(usage.into()),
        }
    }
    let path = path.ok_or_else(|| usage.to_string())?;
    // The file must open before we listen: an error now is better than
    // one per connection.
    let opts = platodb_store::Options {
        busy_timeout: Duration::from_millis(busy),
        group_commit: true,
        ..options()
    };
    let host = System::from_env()?;
    Database::open_os(&path, opts, Box::new(host))
        .and_then(Database::close)
        .map_err(|e| format!("{}: {e}", path.display()))?;
    let listener = TcpListener::bind(&listen)
        .map_err(|e| format!("cannot listen on {listen}: {e}"))?;
    let addr = listener.local_addr().map_err(|e| e.to_string())?;
    println!(
        "platodb {} serving {} on {addr} (PostgreSQL protocol 3; trust: no \
         password)",
        env!("CARGO_PKG_VERSION"),
        path.display()
    );
    if !addr.ip().is_loopback() {
        eprintln!(
            "platodb serve: warning: {addr} is reachable from other \
             machines, and anyone who reaches it can read and change {}",
            path.display()
        );
    }
    let server = platodb_server::Server {
        open: Box::new(move || {
            let host = System::from_env()?;
            Database::open_os(&path, opts, Box::new(host))
                .map_err(|e| e.to_string())
        }),
        max_connections: max,
    };
    platodb_server::serve(listener, server).map_err(|e| e.to_string())
}
