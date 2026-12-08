//! platodb's virtual machine. Chapter 9: the program format (`.pbc`), the
//! instruction set, platodb assembly with an assembler and a disassembler
//! that round-trip, and the interpreter. Chapter 10: the instructions
//! that compute values (`eval`), with their semantics written down in the
//! spec, and the host interface for the clock and random numbers
//! (`host`). Chapter 11: the verifier (`verify`), which proves the
//! rules a run would otherwise check, and fuel for every run. Chapter
//! 12: cursors on named keyspaces, looked up in the file's catalog.
//! Chapter 13: runs that pause at each row (`Run`), and programs that
//! declare their results (`.result`), which the verifier checks.
//! Chapter 16: documents: the `json` type, the SQL/JSON path language
//! (`jsonpath`) and item cursors over the parts of a document.
//! Chapter 18: linking (`link`), the programs of several requests, from
//! any front ends, as one program and one transaction.
//! Chapter 23: the JIT's side of the machine (`jit`): what compiled
//! code runs and how it hands the rest back to the interpreter; the
//! group table (`group`) and the top-N sorter.
#![forbid(unsafe_code)]

pub mod asm;
mod colscan;
pub mod disasm;
mod eval;
mod group;
mod hash;
pub mod host;
pub mod input;
pub mod interp;
pub mod intrinsic;
pub mod jit;
pub mod jsonpath;
pub mod link;
pub mod op;
pub mod program;
mod sort;
pub mod stored;
pub mod verify;

pub use asm::{AsmError, assemble};
pub use disasm::disassemble;
/// What a hash table may split into, and what a sorter or hash table
/// counts for each pair beyond its bytes (chapter 15's planner reads
/// both).
pub use hash::MAX_BATCHES;
pub use host::{Fixed, Host};
pub use interp::{Run, Stats, VmError, run, run_unverified};
pub use link::link;
pub use op::{Instr, Op};
pub use program::{LoadError, Program, ResultCol};
pub use sort::{PAIR_COST, TOP_MAX};
pub use verify::{Rejected, Verified, VerifiedProgram, verify};

/// A program from a file's bytes: a `.pbc` if they start with the
/// program magic, otherwise platodb assembly text. Assembly never starts
/// with a zero byte, so the two cannot be confused.
pub fn load(bytes: &[u8]) -> Result<Program, String> {
    if bytes.starts_with(program::MAGIC) {
        return Program::decode(bytes).map_err(|e| e.to_string());
    }
    let text = std::str::from_utf8(bytes)
        .map_err(|_| "neither a program nor UTF-8 assembly".to_string())?;
    assemble(text).map_err(|e| e.to_string())
}

/// The `cast` instruction's rule (spec 11.6), for a compiler that folds
/// a cast of a constant: the same function the interpreter calls, so a
/// folded value and a computed one cannot differ. The error is the
/// SQLSTATE and message the instruction would raise.
pub fn cast(
    v: &platodb_format::Value,
    to: program::Type,
) -> Result<platodb_format::Value, (Option<&'static str>, String)> {
    eval::cast(v, to).map_err(|f| (f.code, f.msg))
}

/// Whether `cast` converts values of type `from` to `to` at all (spec
/// 11.6): what the verifier asks of a `cast` instruction.
pub fn can_cast(from: program::Type, to: program::Type) -> bool {
    // From text, any type: whether a value converts is the value's
    // business (22P02 at run time), as in PostgreSQL (chapter 14).
    // Chapter 16: bytes to json likewise (22P03 for bytes that are not
    // an encoding).
    from == program::Type::Text
        || (from, to) == (program::Type::Bytes, program::Type::Json)
        || eval::cast(&verify::witness(from), to).is_ok()
}

/// JSON_VALUE with NULL ON EMPTY and NULL ON ERROR (chapter 16), in
/// Rust: the value of a path index's term for one document, which
/// CREATE INDEX writes and `platodb check` expects. The programs that
/// write rows compute it with `json_path`, `json_one` and
/// `json_scalar`; the check proves the two agree.
pub fn json_value(
    doc: &platodb_format::Value,
    path: &jsonpath::Path,
    ty: program::Type,
) -> platodb_format::Value {
    use platodb_format::Value;
    let Value::Json(d) = doc else {
        return Value::Null;
    };
    match path.eval(d).as_deref() {
        Ok([one]) => interp::json_scalar(one, ty).unwrap_or(Value::Null),
        _ => Value::Null,
    }
}
