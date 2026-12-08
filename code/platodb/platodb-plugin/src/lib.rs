//! platodb's plugins (chapter 25): front ends that someone else wrote,
//! loaded at run time as WebAssembly modules. A plugin gets text (a
//! description of the tables it may read, and a request in its own
//! language) and gives back text (a program in platodb assembly, or an
//! error). That is all it can do: it imports nothing, so it cannot open
//! a file, read a clock or reach the database; wasmtime runs it with a
//! fuel budget and a memory limit, in a fresh instance for every
//! request. Its program then goes through the verifier like every other
//! program, and the host lets it open only the tables it was shown, to
//! read (spec 13.8).
#![forbid(unsafe_code)]

use platodb::{Database, Source, Value};
use platodb_sql::graph::Graph;
use platodb_sql::table::{Place, Table};
use platodb_vm::program::{Mode, Program};
use std::fmt;
use wasmtime::{
    Config, Engine, ExternType, Instance, Module, ResourceLimiter, Store, Trap,
    ValType,
};

/// The version of the ABI this host speaks (spec 13.8.1).
pub const ABI: i32 = 1;
/// Fuel for one request: about ten million WebAssembly instructions.
pub const FUEL: u64 = 10_000_000;
/// A plugin's memory may grow to 16 MiB (256 pages of 64 KiB).
pub const MEMORY: usize = 16 << 20;
/// The longest program text a plugin may hand back: 1 MiB.
pub const OUTPUT: usize = 1 << 20;

/// What went wrong, with a SQLSTATE-style code (spec A.1).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PluginError {
    pub code: &'static str,
    pub msg: String,
}

impl fmt::Display for PluginError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "error {}: {}", self.code, self.msg)
    }
}

impl std::error::Error for PluginError {}

fn err(code: &'static str, msg: String) -> PluginError {
    PluginError { code, msg }
}

/// A plugin, compiled to machine code and checked against the ABI, but
/// not yet run: each request gets its own instance.
pub struct Plugin {
    name: String,
    engine: Engine,
    module: Module,
}

/// What one request cost the plugin, and what it gave back.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Output {
    pub text: String,
    pub fuel: u64,
    pub memory: usize,
}

/// The store's own state: the memory limit, and what the plugin asked
/// for when it went over it.
struct Limits {
    max: usize,
    asked: Option<usize>,
}

impl ResourceLimiter for Limits {
    fn memory_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        if desired > self.max {
            // A trap, not a failed memory.grow: the plugin stops at the
            // instruction that asked, and the host says why.
            self.asked = Some(desired);
            return Err(wasmtime::Error::msg("memory limit"));
        }
        Ok(true)
    }

    fn table_growing(
        &mut self,
        _current: usize,
        desired: usize,
        _maximum: Option<usize>,
    ) -> wasmtime::Result<bool> {
        Ok(desired <= 10_000)
    }
}

/// The exports the ABI requires, with their types (spec 13.8.1).
const EXPORTS: [(&str, &[ValType], &[ValType]); 3] = [
    ("plugin_abi", &[], &[ValType::I32]),
    ("plugin_alloc", &[ValType::I32], &[ValType::I32]),
    (
        "plugin_compile",
        &[ValType::I32, ValType::I32, ValType::I32, ValType::I32],
        &[ValType::I64],
    ),
];

fn same(a: impl Iterator<Item = ValType>, b: &[ValType]) -> bool {
    let a: Vec<ValType> = a.collect();
    a.len() == b.len() && a.iter().zip(b).all(|(x, y)| ValType::eq(x, y))
}

impl Plugin {
    /// Compiles a module and checks its imports and exports. `name` is
    /// for messages only.
    pub fn load(name: &str, bytes: &[u8]) -> Result<Plugin, PluginError> {
        let bad = |m: String| err("39000", format!("plugin {name}: {m}"));
        let mut config = Config::new();
        // Fuel: wasmtime counts the instructions the plugin runs and
        // traps when the budget is spent. NaN canonicalization: the same
        // bits for every NaN on every CPU, so a plugin's output does not
        // depend on the machine (spec 2.1.4's rule for platodb itself).
        config.consume_fuel(true);
        config.cranelift_nan_canonicalization(true);
        config.max_wasm_stack(512 << 10);
        let engine = Engine::new(&config).map_err(|e| bad(format!("{e:#}")))?;
        let module = Module::new(&engine, bytes)
            .map_err(|e| bad(format!("not a WebAssembly module: {e:#}")))?;
        // spec 13.8.2: no capabilities. Any import is a door out of the
        // sandbox, so a module that asks for one is refused.
        if let Some(i) = module.imports().next() {
            return Err(bad(format!(
                "imports {}.{}; a plugin may import nothing",
                i.module(),
                i.name()
            )));
        }
        match module.get_export("memory") {
            Some(ExternType::Memory(_)) => {}
            _ => return Err(bad("exports no memory".into())),
        }
        for (export, params, results) in EXPORTS {
            let ok = match module.get_export(export) {
                Some(ExternType::Func(f)) => {
                    same(f.params(), params) && same(f.results(), results)
                }
                _ => false,
            };
            if !ok {
                return Err(bad(format!(
                    "no function {export} of the right type"
                )));
            }
        }
        Ok(Plugin {
            name: name.to_string(),
            engine,
            module,
        })
    }

    /// Runs the plugin on one request, in a new instance with FUEL and
    /// MEMORY: the program text it returns, or why it was stopped.
    pub fn compile(
        &self,
        catalog: &str,
        request: &str,
    ) -> Result<Output, PluginError> {
        let limits = Limits {
            max: MEMORY,
            asked: None,
        };
        let mut store = Store::new(&self.engine, limits);
        store.limiter(|l| l);
        store
            .set_fuel(FUEL)
            .map_err(|e| err("XX000", format!("{e:#}")))?;
        let result = self.call(&mut store, catalog, request);
        let fuel = FUEL - store.get_fuel().unwrap_or(0);
        let name = &self.name;
        let asked = store.data().asked;
        let out = match result {
            Ok(out) => out,
            Err(_) if asked.is_some() => {
                return Err(err(
                    "53200",
                    format!(
                        "plugin {name} asked for {} bytes of memory; its \
                         limit is {MEMORY}",
                        asked.unwrap_or(0)
                    ),
                ));
            }
            Err(Stop::Trap(Trap::OutOfFuel)) => {
                return Err(err(
                    "54000",
                    format!("plugin {name} used up its fuel of {FUEL}"),
                ));
            }
            Err(Stop::Trap(t)) => {
                return Err(err(
                    "38000",
                    format!("plugin {name} stopped: {t}, after {fuel} fuel"),
                ));
            }
            Err(Stop::Abi(m)) => {
                return Err(err("39000", format!("plugin {name}: {m}")));
            }
        };
        Ok(Output {
            text: out.0,
            fuel,
            memory: out.1,
        })
    }

    /// The ABI's calls (spec 13.8.1): copy both texts into the plugin's
    /// memory, call plugin_compile, and read the answer back, checking
    /// every offset the plugin hands us.
    fn call(
        &self,
        store: &mut Store<Limits>,
        catalog: &str,
        request: &str,
    ) -> Result<(String, usize), Stop> {
        let instance = Instance::new(&mut *store, &self.module, &[])?;
        let abi =
            instance.get_typed_func::<(), i32>(&mut *store, "plugin_abi")?;
        let alloc =
            instance.get_typed_func::<i32, i32>(&mut *store, "plugin_alloc")?;
        let compile = instance.get_typed_func::<(i32, i32, i32, i32), i64>(
            &mut *store,
            "plugin_compile",
        )?;
        let memory = instance
            .get_memory(&mut *store, "memory")
            .ok_or_else(|| Stop::Abi("exports no memory".into()))?;
        let version = abi.call(&mut *store, ())?;
        if version != ABI {
            return Err(Stop::Abi(format!(
                "speaks ABI {version}; this platodb speaks {ABI}"
            )));
        }
        let put = |store: &mut Store<Limits>, text: &str| {
            let len = text.len() as i32;
            let at = alloc.call(&mut *store, len)?;
            memory
                .write(&mut *store, at as u32 as usize, text.as_bytes())
                .map_err(|_| {
                    Stop::Abi(format!(
                        "plugin_alloc({len}) gave {at}, outside its memory"
                    ))
                })?;
            Ok::<(i32, i32), Stop>((at, len))
        };
        let (cp, cl) = put(store, catalog)?;
        let (rp, rl) = put(store, request)?;
        let packed = compile.call(&mut *store, (cp, cl, rp, rl))? as u64;
        let (at, len) = ((packed >> 32) as usize, packed as u32 as usize);
        if len > OUTPUT {
            return Err(Stop::Abi(format!(
                "returned {len} bytes; the limit is {OUTPUT}"
            )));
        }
        let data = memory.data(&*store);
        let bytes = data.get(at..at + len).ok_or_else(|| {
            Stop::Abi(format!(
                "returned bytes {at}..{} outside its memory of {}",
                at + len,
                data.len()
            ))
        })?;
        let text = String::from_utf8(bytes.to_vec())
            .map_err(|_| Stop::Abi("returned text that is not UTF-8".into()))?;
        Ok((text, data.len()))
    }
}

/// Why a call into the plugin stopped early.
enum Stop {
    Trap(Trap),
    Abi(String),
}

impl From<wasmtime::Error> for Stop {
    fn from(e: wasmtime::Error) -> Stop {
        match e.downcast_ref::<Trap>() {
            Some(t) => Stop::Trap(*t),
            None => Stop::Abi(format!("{e:#}")),
        }
    }
}

/// What a plugin is shown of the database, and so all it may read: the
/// SQL tables (not platodb's own, not key-value spaces such as
/// `sessions`) and the edge tables of property graphs (spec 13.8.3).
pub struct Catalog {
    pub text: String,
    pub tables: Vec<String>,
}

/// The catalog a plugin sees, one line a table and one an edge table:
/// `table users id:int:k0 name:text:v0 ...` (column, type, and where
/// its value is: key part k or value column v), and `edge follows users
/// users` (an edge table whose key starts (source, destination)).
pub fn describe(db: &Database) -> Result<Catalog, platodb::Error> {
    let mut text = String::new();
    let mut tables = Vec::new();
    let list = db.keyspaces()?;
    for ks in &list {
        let Some(def) = &ks.table else { continue };
        if ks.name.starts_with("platodb_") {
            continue;
        }
        let Ok(t) = Table::parse(def) else { continue };
        text.push_str(&format!("table {}", t.name));
        for c in 0..t.visible() {
            if t.virtual_of(c).is_some() {
                continue;
            }
            let at = match t.place(c) {
                Place::Key(k) => format!("k{k}"),
                Place::Value(v) => format!("v{v}"),
            };
            text.push_str(&format!(
                " {}:{}:{at}",
                t.col_name(c),
                t.ty(c).name()
            ));
        }
        text.push('\n');
        tables.push(t.name);
    }
    let mut defs = Vec::new();
    // The first CREATE GRAPH makes platodb_graph (chapter 17).
    if list.iter().any(|k| k.name == "platodb_graph") {
        let sql = Source::sql("SELECT definition FROM platodb_graph");
        db.exec(sql, &[], |row| {
            if let Some(Value::Text(d)) = row.first() {
                defs.push(d.clone());
            }
        })?;
    }
    for d in defs {
        let Ok(g) = Graph::parse(&d) else { continue };
        for e in g.edges {
            // EdgeDef's pairs: (the edge table's column, the table it
            // refers to).
            if edge_keyed(db, &e.table, &e.source.0, &e.destination.0) {
                text.push_str(&format!(
                    "edge {} {} {}\n",
                    e.table, e.source.1, e.destination.1
                ));
            }
        }
    }
    Ok(Catalog { text, tables })
}

/// Whether an edge table's key is (source, destination): then `expand`
/// finds a vertex's edges by key prefix and the destination is key part
/// 1 (spec 8.2.14).
fn edge_keyed(db: &Database, table: &str, src: &str, dst: &str) -> bool {
    let Ok(list) = db.keyspaces() else {
        return false;
    };
    let Some(def) = list.iter().find(|k| k.name == table) else {
        return false;
    };
    let Some(Ok(t)) = def.table.as_deref().map(Table::parse) else {
        return false;
    };
    let name = |c: &usize| t.col_name(*c);
    t.key.len() == 2 && name(&t.key[0]) == src && name(&t.key[1]) == dst
}

/// spec 13.8.3: a plugin's program may open only the tables it was
/// shown, and only to read. The verifier has already proved that the
/// program writes through no other cursor than a write cursor.
pub fn admit(p: &Program, cat: &Catalog) -> Result<(), PluginError> {
    for (i, c) in p.cursors.iter().enumerate() {
        let scratch = matches!(
            c.mode,
            Mode::Sort | Mode::Hash | Mode::Items | Mode::Group
        );
        if scratch {
            continue;
        }
        if c.mode != Mode::Read {
            return Err(err(
                "42501",
                format!(
                    "the plugin's program opens c{i} on {} to {}; a plugin \
                     may only read",
                    c.keyspace,
                    c.mode.name()
                ),
            ));
        }
        if !cat.tables.contains(&c.keyspace) {
            return Err(err(
                "42501",
                format!(
                    "the plugin's program reads {}, which the plugin was \
                     not shown",
                    c.keyspace
                ),
            ));
        }
    }
    Ok(())
}
