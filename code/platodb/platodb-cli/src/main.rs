//! The `platodb` command line. Chapter 2 gave it `--version`; chapter 3
//! added `init`, `inspect` and the `debug` tools for keys, rows and
//! checksums; chapter 4 adds the pager and buffer pool tools; chapter 5
//! adds `kv` and the B+tree tools; chapter 6 adds `check`, `wal`,
//! `checkpoint` and the crash loop; chapter 7 adds `session` and the
//! Hermitage tests; chapter 8 adds `debug verify` and the sync modes
//! (PLATODB_SYNC); chapter 9 adds `asm`, `disasm` and `run`, the virtual
//! machine; chapter 10 gives `run` a host (PLATODB_NOW, PLATODB_SEED);
//! chapter 11 adds `verify`, the stored programs (`store`, `call`,
//! `programs`) and fuel (PLATODB_FUEL); chapter 12 adds keyspaces
//! (`keyspace`, `keyspaces`, `catalog`), the key-value front end (`kv OP
//! FILE KEYSPACE ...`) and `explain`; chapter 13 adds `sql`, statements
//! of the SQL front end; chapter 14 makes `check` check every index
//! against its table, and gives `sql` sort memory (PLATODB_SORT_MEM),
//! page counts (PLATODB_PAGES) and reference intrinsics
//! (PLATODB_REFERENCE); chapter 18 adds `txn`, requests of several front
//! ends as one transaction, and the cross-model crash loop. Chapter 21
//! adds `shell`, the interactive shell with its dot commands, and
//! `export` and `import`, a database as one file. Chapter 22 adds `serve`,
//! the database over PostgreSQL's wire protocol.
#![forbid(unsafe_code)]

mod columns;
mod crash;
mod debug;
mod dump;
mod front;
mod hermitage;
mod inspect;
mod kv;
#[cfg(feature = "plugin")]
mod plugin;
mod pool;
mod serve;
mod session;
mod shell;
mod sql;
mod sqlcrash;
mod tree;
mod vm;
mod wal;
mod xcrash;

use std::process::ExitCode;

const VERSION: &str = env!("CARGO_PKG_VERSION");
const USAGE: &str = "\
usage: platodb [--version | --help]
       platodb shell [--mode MODE] [FILE]  the interactive shell (.help)
       platodb serve FILE [--listen ADDR] [--busy-timeout MS]
                     [--max-connections N]  serve FILE to PostgreSQL
                                clients (127.0.0.1:5433; no password)
       platodb export FILE OUT         the database as one new file
       platodb import FILE FROM        replace FILE with a platodb file
       platodb init FILE
       platodb inspect FILE
       platodb check FILE              recover, then check every page
       platodb wal FILE                the WAL's frames
       platodb checkpoint FILE         copy the WAL into the file
       platodb kv put FILE KEY VALUE...  store a row under a key
       platodb kv get FILE KEY
       platodb kv del FILE KEY
       platodb kv scan FILE [from=KEY to=KEY reverse=yes limit=N]
       platodb keyspace create FILE NAME key=TYPE,... [value=TYPE,...]
       platodb keyspace drop FILE NAME
       platodb keyspaces FILE          keyspaces and their schemas
       platodb catalog FILE            the catalog's keys and rows
       platodb columns FILE TABLE      a table's column copy: encodings,
                                bytes and pages per column
       platodb kv get|put|del FILE KEYSPACE VALUE...  the KV front end
       platodb kv scan FILE KEYSPACE [prefix V...|from V...] [limit N]
       platodb kv batch FILE OP KEYSPACE VALUE... [; OP ...]
       platodb explain FILE get|put|del|scan|batch KEYSPACE ...
                                       the program a request compiles to
       platodb sql FILE [STATEMENTS]   SQL statements, or read from stdin;
                                PLATODB_SORT_MEM=BYTES, PLATODB_PAGES=1,
                                PLATODB_REFERENCE=1, PLATODB_COLUMNS=off
       platodb txn FILE [explain]     requests from stdin, one a line (sql
                                STATEMENT, or put|del|get KEYSPACE ...),
                                as one transaction
       platodb session FILE [busy=MS]  transactions, one command a line
       platodb asm PROGRAM.pasm [OUT.pbc]  assemble a program
       platodb disasm PROGRAM.pbc      a program as assembly
       platodb run FILE PROGRAM [ARG...]  verify and run a program (.pasm or
                                .pbc); PLATODB_NOW=ts:N, PLATODB_SEED=N fix
                                the host, PLATODB_FUEL=N sets the fuel
       platodb verify PROGRAM...       the verifier's verdict on programs
       platodb store FILE PROGRAM...   verify and keep programs in the file
       platodb call FILE NAME [ARG...]  verify and run a stored program
       platodb programs FILE           the stored programs
       platodb plugin [explain] FILE PLUGIN.wasm REQUEST
                                       a request in a plugin's language
                                (a build with --features plugin)
       platodb debug key VALUE...      encode a key, part by part
       platodb debug decode HEX        decode a key
       platodb debug sort VALUE...     sort values by their key bytes
       platodb debug row VALUE...      encode a row
       platodb debug crc32c TEXT       CRC32C of the text's bytes
       platodb debug dump FILE OFFSET LEN  bytes in hex
       platodb debug flip FILE OFFSET  invert the low bit of one byte
       platodb debug grow FILE N [frames=F]  append N empty pages
       platodb debug pages FILE [FIRST [COUNT]]  page headers
       platodb debug cache FILE [frames=N lookups=N scans=N seed=N
                                 once=yes policy=lru|clock|2q]
       platodb debug memory FRAMES     memory of a buffer pool
       platodb debug load FILE N [seed=S order=sorted frames=F
                                  split=half truncate=no]  N sessions
       platodb debug delete FILE N PERCENT [seed=S]
       platodb debug sessions N [seed=S order=sorted]  the same, as SQL
       platodb debug blob FILE KEY BYTES  store a long value
       platodb debug tree FILE [show=LEVELS]  the tree's shape
       platodb debug check FILE        the same as platodb check
       platodb debug commits FILE N [seed=S]  N one-put commits, timed
       platodb debug writer FILE [seed=S from=I step=yes]
                                       commit until killed
       platodb debug crash FILE [kills=N seed=S max_ms=M verbose=yes]
                                       kill the writer N times, check
       platodb debug sqlcrash FILE [kills=N seed=S max_ms=M
                                layout=columnar]
                                       the same with SQL and two indexes
       platodb debug verify FILE [seed=S min=N max=M]
                                       the writer's file against its model
       platodb debug xcrash FILE [kills=N seed=S max_ms=M]
                                       kill a writer of transactions over
                                       four models N times, check
       platodb debug hermitage DIR [sqlite=PATH only=TEST]
                                       isolation tests, two processes
       platodb debug plant FILE NAME PROGRAM  store a program unverified
       platodb debug version FILE READ WRITE  set the format versions";

/// What the command line asked for. Parsing is kept apart from acting on
/// it, so a unit test can check it without starting a process.
#[derive(Debug, PartialEq, Eq)]
enum Command {
    Version,
    Help,
    Init(String),
    Inspect(String),
    Debug(String, Vec<String>),
    Kv(Vec<String>),
    /// Chapter 12: `kv OP FILE KEYSPACE ...`, through the front end.
    Front(String, Vec<String>),
    Session(Vec<String>),
    /// Chapter 13: `sql FILE [STATEMENTS]`.
    Sql(Vec<String>),
    /// Chapter 18: `txn FILE [explain]`.
    Txn(Vec<String>),
    /// Chapter 21: `shell [--mode MODE] [FILE]`.
    Shell(Vec<String>),
    /// Chapter 22: `serve FILE [--listen ADDR] ...`.
    Serve(Vec<String>),
    /// Chapter 21: `export FILE OUT`, `import FILE FROM`.
    Copy(String, String, String),
    /// Chapter 25: `plugin [explain] FILE PLUGIN.wasm REQUEST`.
    Plugin(Vec<String>),
    /// `asm`, `disasm`, `run`: the virtual machine (chapter 9); `verify`,
    /// `store`, `call`, `programs` (chapter 11).
    Vm(String, Vec<String>),
    /// `check`, `wal`, `checkpoint`: one file each.
    File(String, Vec<String>),
    Unknown(String),
}

fn parse(args: &[String]) -> Command {
    let rest = || args[1..].to_vec();
    match args.first().map(String::as_str) {
        None | Some("--help" | "-h") => Command::Help,
        Some("--version" | "-V") => Command::Version,
        Some("init") if args.len() == 2 => Command::Init(args[1].clone()),
        Some("inspect") if args.len() == 2 => Command::Inspect(args[1].clone()),
        Some("debug") if args.len() >= 2 => {
            Command::Debug(args[1].clone(), args[2..].to_vec())
        }
        Some("kv") if args.len() >= 3 => Command::Kv(rest()),
        Some(c @ ("keyspace" | "keyspaces" | "catalog" | "explain"))
            if args.len() >= 2 =>
        {
            Command::Front(c.to_string(), rest())
        }
        Some("session") if args.len() >= 2 => Command::Session(rest()),
        Some("sql") if args.len() >= 2 => Command::Sql(rest()),
        Some("txn") if args.len() >= 2 => Command::Txn(rest()),
        Some("shell") => Command::Shell(rest()),
        Some("serve") if args.len() >= 2 => Command::Serve(rest()),
        Some(c @ ("export" | "import")) if args.len() == 3 => {
            Command::Copy(c.to_string(), args[1].clone(), args[2].clone())
        }
        Some(
            c @ ("asm" | "disasm" | "run" | "verify" | "store" | "call"
            | "programs"),
        ) => Command::Vm(c.to_string(), rest()),
        Some("plugin") => Command::Plugin(rest()),
        Some(c @ ("check" | "wal" | "checkpoint")) if args.len() == 2 => {
            Command::File(c.to_string(), rest())
        }
        // Chapter 19: a table's column copy.
        Some(c @ "columns") if args.len() == 3 => {
            Command::File(c.to_string(), rest())
        }
        Some(
            other @ ("init" | "inspect" | "debug" | "kv" | "check" | "wal"
            | "checkpoint" | "session" | "sql" | "txn" | "columns"
            | "export" | "import" | "serve"),
        ) => Command::Unknown(format!("{other} {}", rest().join(" "))),
        Some(other) => Command::Unknown(other.to_string()),
    }
}

fn main() -> ExitCode {
    // args_os, not args: std::env::args panics on an argument that is not
    // valid Unicode, and platodb never panics on input.
    let args: Vec<String> = std::env::args_os()
        .skip(1)
        .map(|a| a.to_string_lossy().into_owned())
        .collect();
    // Chapter 23: PLATODB_JIT, in a build with the JIT.
    #[cfg(feature = "jit")]
    if let Err(e) = platodb_jit::from_env() {
        eprintln!("platodb: {e}");
        return ExitCode::from(2);
    }
    let result = match parse(&args) {
        Command::Version if cfg!(feature = "jit") => {
            println!("platodb {VERSION} (JIT: wasmtime with Cranelift)");
            Ok(())
        }
        Command::Version => {
            println!("platodb {VERSION}");
            Ok(())
        }
        Command::Help => {
            println!("{USAGE}");
            Ok(())
        }
        Command::Init(path) => inspect::init(&path),
        Command::Inspect(path) => inspect::inspect(&path),
        Command::Debug(tool, values) => debug::run(&tool, &values),
        // Chapter 12: a request that names a keyspace of the file goes to
        // the front end; chapter 5's form (`kv get FILE KEY`) stays.
        Command::Kv(args) if front::names_keyspace(&args) => front::kv(&args),
        Command::Kv(args) => kv::run(&args),
        Command::Front(cmd, args) => match cmd.as_str() {
            "kv" => front::kv(&args),
            "keyspace" => front::keyspace(&args),
            "keyspaces" => front::keyspaces(&args),
            "catalog" => front::dump(&args),
            _ => front::explain(&args),
        },
        Command::Session(args) => session::run(&args),
        Command::Sql(args) => sql::run(&args),
        Command::Txn(args) => sql::txn(&args),
        Command::Shell(args) => shell::run(&args),
        Command::Serve(args) => serve::run(&args),
        Command::Copy(cmd, file, other) => copy(&cmd, &file, &other),
        Command::Vm(cmd, args) => match cmd.as_str() {
            "asm" => vm::asm(&args),
            "disasm" => vm::disasm(&args),
            "verify" => vm::verify(&args),
            "store" => vm::store(&args),
            "call" => vm::call(&args),
            "programs" => vm::programs(&args),
            _ => vm::run(&args),
        },
        // Chapter 25: plugins, in a build that has them.
        #[cfg(feature = "plugin")]
        Command::Plugin(args) => plugin::run(&args),
        #[cfg(not(feature = "plugin"))]
        Command::Plugin(_) => Err("this platodb has no plugins; build it \
                                   with --features plugin"
            .into()),
        Command::File(cmd, args) => match cmd.as_str() {
            "check" => tree::check_file(&args),
            "columns" => columns::report(&args),
            "wal" => wal::list(&args),
            _ => wal::checkpoint(&args),
        },
        Command::Unknown(arg) => {
            eprintln!("platodb: unknown argument '{}'", arg.trim_end());
            eprintln!("{USAGE}");
            return ExitCode::from(2);
        }
    };
    match result {
        Ok(()) => ExitCode::SUCCESS,
        Err(msg) => {
            eprintln!("platodb: {msg}");
            ExitCode::FAILURE
        }
    }
}

/// `export FILE OUT` and `import FILE FROM` (spec 4.12).
fn copy(cmd: &str, file: &str, other: &str) -> Result<(), String> {
    use std::path::Path;
    let (f, o) = (Path::new(file), Path::new(other));
    let e = |e: platodb::Error| e.to_string();
    if cmd == "export" {
        let c = platodb::files::export(f, o, inspect::options()).map_err(e)?;
        println!(
            "exported {file}: {} pages, {} bytes to {other}",
            c.pages, c.bytes
        );
    } else {
        let c = platodb::files::import(f, o, inspect::options()).map_err(e)?;
        println!(
            "imported {other}: {} pages, {} bytes into {file}",
            c.pages, c.bytes
        );
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn args(list: &[&str]) -> Vec<String> {
        list.iter().map(|s| s.to_string()).collect()
    }

    #[test]
    fn version_flags() {
        assert_eq!(parse(&args(&["--version"])), Command::Version);
        assert_eq!(parse(&args(&["-V"])), Command::Version);
    }

    #[test]
    fn no_arguments_is_help() {
        assert_eq!(parse(&[]), Command::Help);
    }

    #[test]
    fn unknown_argument_is_kept_for_the_message() {
        assert_eq!(
            parse(&args(&["--frobnicate"])),
            Command::Unknown("--frobnicate".to_string())
        );
    }

    #[test]
    fn file_commands() {
        assert_eq!(
            parse(&args(&["inspect", "new.db"])),
            Command::Inspect("new.db".to_string())
        );
        assert_eq!(
            parse(&args(&["debug", "key", "42", "'a'"])),
            Command::Debug("key".to_string(), args(&["42", "'a'"]))
        );
        assert!(matches!(parse(&args(&["init"])), Command::Unknown(_)));
    }
}
