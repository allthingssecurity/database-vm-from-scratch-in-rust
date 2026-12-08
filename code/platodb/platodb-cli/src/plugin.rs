//! `platodb plugin` (chapter 25): a request in a plugin's language,
//! compiled by the plugin (a WebAssembly module run by wasmtime with no
//! imports, fuel and a memory limit) into platodb assembly, which is
//! verified, admitted (only the tables the plugin was shown, only to
//! read) and run like any other program. With `explain`, the program is
//! printed instead. PLATODB_TRACE=plugin prints what the plugin cost.
use crate::inspect::options;
use crate::vm::System;
use platodb::{Database, Source, script};
use platodb_plugin::{Plugin, admit, describe};
use std::path::Path;

pub fn run(args: &[String]) -> Result<(), String> {
    let (explain, rest) = match args {
        [e, rest @ ..] if e == "explain" => (true, rest),
        _ => (false, args),
    };
    let [path, file, request] = rest else {
        return Err(
            "usage: platodb plugin [explain] FILE PLUGIN.wasm REQUEST".into()
        );
    };
    let bytes = std::fs::read(file).map_err(|e| format!("{file}: {e}"))?;
    let name = Path::new(file)
        .file_name()
        .map_or(file.clone(), |n| n.to_string_lossy().into_owned());
    let plugin = Plugin::load(&name, &bytes).map_err(|e| e.to_string())?;
    let host = System::from_env()?;
    let db = Database::open_os(Path::new(path), options(), Box::new(host))
        .map_err(|e| format!("{path}: {e}"))?;
    let catalog = describe(&db).map_err(|e| e.to_string())?;
    let out = plugin
        .compile(&catalog.text, request)
        .map_err(|e| e.to_string())?;
    if std::env::var("PLATODB_TRACE")
        .is_ok_and(|v| v.split(',').any(|t| t == "plugin"))
    {
        for line in catalog.text.lines() {
            eprintln!("plugin {name} was shown: {line}");
        }
        eprintln!(
            "plugin {name}: {} bytes in, {} bytes out, {} fuel, {} bytes \
             of memory",
            catalog.text.len() + request.len(),
            out.text.len(),
            out.fuel,
            out.memory
        );
    }
    // spec 13.8.1: `ok` and the program, or `error` and a message about
    // the request, which is the user's syntax error, not the plugin's.
    let text = match out.text.split_once('\n') {
        Some(("ok", program)) => program,
        Some(("error", msg)) => {
            return Err(format!("error 42601: {}", msg.trim_end()));
        }
        _ => {
            return Err(format!(
                "error 39000: plugin {name} answered neither ok nor error"
            ));
        }
    };
    if explain {
        print!("{text}");
        return db.close().map_err(|e| e.to_string());
    }
    // The verifier first, as for every program (spec 10), then what
    // this plugin may touch (spec 13.8.3).
    let mut st = db
        .prepare(Source::Asm(text.to_string()))
        .map_err(|e| format!("plugin {name}'s program: {e}"))?;
    admit(st.program(), &catalog).map_err(|e| e.to_string())?;
    while st.step().map_err(|e| e.to_string())? {
        let row: Vec<String> = st.row().iter().map(|v| v.to_string()).collect();
        println!("({})", row.join(", "));
    }
    if let Some(s) = st.stats() {
        println!("{}", script::counts_line(&s, None));
    }
    drop(st);
    db.close().map_err(|e| e.to_string())
}
