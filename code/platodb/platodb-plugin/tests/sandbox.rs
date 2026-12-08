//! Chapter 25: hand-made modules, one for each way a plugin can go
//! wrong, and what the host says about each (spec 13.8).
use platodb_plugin::{FUEL, MEMORY, Plugin, admit, describe};
use wasm_encoder::{
    BlockType, CodeSection, ConstExpr, DataSection, EntityType, ExportKind,
    ExportSection, Function, FunctionSection, ImportSection, Instruction as I,
    MemArg, MemArgTarget, MemorySection, MemoryType, Module, TypeSection,
    ValType,
};

const GOOD: &[u8] = b"ok\n.program t\n        halt\n";

/// A module with the ABI's exports; `body` is plugin_compile's code.
fn module(body: &[I], import: bool) -> Vec<u8> {
    let mut types = TypeSection::new();
    types.ty().function([], [ValType::I32]);
    types.ty().function([ValType::I32], [ValType::I32]);
    types.ty().function([ValType::I32; 4], [ValType::I64]);
    let mut imports = ImportSection::new();
    if import {
        imports.import("env", "clock", EntityType::Function(0));
    }
    let base = u32::from(import);
    let mut funcs = FunctionSection::new();
    for t in 0..3 {
        funcs.function(t);
    }
    let mut mems = MemorySection::new();
    mems.memory(MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    });
    let mut exports = ExportSection::new();
    exports.export("memory", ExportKind::Memory, 0);
    exports.export("plugin_abi", ExportKind::Func, base);
    exports.export("plugin_alloc", ExportKind::Func, base + 1);
    exports.export("plugin_compile", ExportKind::Func, base + 2);
    let mut code = CodeSection::new();
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(1)).instruction(&I::End);
    code.function(&f);
    let mut f = Function::new([]);
    f.instruction(&I::I32Const(1024)).instruction(&I::End);
    code.function(&f);
    let mut f = Function::new([]);
    for i in body {
        f.instruction(i);
    }
    f.instruction(&I::End);
    code.function(&f);
    let mut data = DataSection::new();
    data.active(0, &ConstExpr::i32_const(0), GOOD.iter().copied());
    let mut m = Module::new();
    m.section(&types);
    if import {
        m.section(&imports);
    }
    m.section(&funcs)
        .section(&mems)
        .section(&exports)
        .section(&code)
        .section(&data);
    m.finish()
}

fn load(body: &[I]) -> Plugin {
    Plugin::load("t.wasm", &module(body, false)).unwrap()
}

fn code_of(p: &Plugin) -> &'static str {
    p.compile("", "x").unwrap_err().code
}

#[test]
fn a_good_plugin_answers() {
    let p = load(&[I::I64Const(GOOD.len() as i64)]);
    let out = p.compile("", "x").unwrap();
    assert_eq!(out.text.as_bytes(), GOOD);
    println!("fuel {}", out.fuel);
    assert_eq!(out.memory, 65536);
}

#[test]
fn imports_are_refused() {
    let e = Plugin::load("t.wasm", &module(&[I::I64Const(0)], true));
    let e = e.err().unwrap();
    assert_eq!(e.code, "39000");
    assert!(e.msg.contains("imports env.clock"), "{}", e.msg);
    let e = Plugin::load("t.wasm", b"\0asm junk").err().unwrap();
    assert_eq!(e.code, "39000");
}

#[test]
fn a_loop_runs_out_of_fuel() {
    let p =
        load(&[I::Loop(BlockType::Empty), I::Br(0), I::End, I::I64Const(0)]);
    let e = p.compile("", "x").unwrap_err();
    assert_eq!(e.code, "54000");
    assert!(e.msg.contains(&FUEL.to_string()));
}

#[test]
fn memory_outside_is_a_trap() {
    let at = MemArg {
        offset: 0,
        align: 3,
        target: MemArgTarget::Memory(0),
        ordering: None,
    };
    let p = load(&[I::I32Const(-16), I::I64Load(at)]);
    assert_eq!(code_of(&p), "38000");
}

#[test]
fn growing_past_the_limit_stops() {
    let pages = (MEMORY / 65536) as i32;
    let p = load(&[
        I::I32Const(pages),
        I::MemoryGrow(0),
        I::Drop,
        I::I64Const(0),
    ]);
    let e = p.compile("", "x").unwrap_err();
    assert_eq!(e.code, "53200");
    assert!(e.msg.contains(&format!("asked for {}", MEMORY + 65536)));
}

#[test]
fn an_answer_outside_memory_is_refused() {
    let p = load(&[I::I64Const((1 << 52) | 10)]);
    assert_eq!(code_of(&p), "39000");
}

#[test]
fn only_shown_tables_and_only_reads() {
    let dir = std::env::temp_dir().join(format!("pl25-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let path = dir.join("t.db");
    let db = platodb::Database::open(&path).unwrap();
    let sql = |s: &str| db.exec(platodb::Source::sql(s), &[], |_| {}).unwrap();
    sql("CREATE TABLE users (id int PRIMARY KEY, name text)");
    db.create_keyspace(
        "sessions",
        &[platodb::Type::Text],
        &[platodb::Type::Int],
    )
    .unwrap();
    let cat = describe(&db).unwrap();
    assert_eq!(cat.text, "table users id:int:k0 name:text:v0\n");
    let prog = |ks: &str, mode: &str| {
        platodb_vm::assemble(&format!(
            ".program p\n.cursor c0 {ks} {mode}\n        halt\n"
        ))
        .unwrap()
    };
    assert!(admit(&prog("users", "read"), &cat).is_ok());
    assert_eq!(
        admit(&prog("users", "write"), &cat).unwrap_err().code,
        "42501"
    );
    assert_eq!(
        admit(&prog("sessions", "read"), &cat).unwrap_err().code,
        "42501"
    );
    drop(db);
    std::fs::remove_dir_all(&dir).ok();
}
