//! The instruction set (spec 8): every opcode with its number, its name
//! in platodb assembly and the kinds of its operands, in one table. The
//! encoder, the loader, the assembler and the disassembler all read this
//! table, so they cannot disagree about an instruction's shape.

/// What one operand is. Each takes one slot of `Instr::a`, except
/// `Regs`, which takes two (the first register and how many).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Arg {
    /// A register: `r3`.
    Reg,
    /// A run of registers: `r1..r3` (first r1, count 3).
    Regs,
    /// A cursor: `c0`.
    Cur,
    /// A constant from the pool: `k2`, or a literal such as `'Pune'`.
    Const,
    /// An instruction to jump to: a label in assembly, an index in bytes.
    Label,
    /// A small number, such as a column index.
    Num,
    /// `read` or `write`.
    Mode,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Op {
    Nop,
    Halt,
    Jump,
    JumpIf,
    JumpIfNot,
    JumpIfNull,
    Loop,
    Fail,
    Load,
    Move,
    Cast,
    And,
    Or,
    Not,
    Eq,
    Ne,
    Lt,
    Le,
    Gt,
    Ge,
    IsDistinct,
    StartsWith,
    Add,
    Sub,
    Mul,
    Div,
    Rem,
    Neg,
    MakeKey,
    MakeRow,
    Column,
    KeyColumn,
    DescKey,
    Open,
    Close,
    First,
    Last,
    SeekGe,
    SeekLe,
    SeekEq,
    Next,
    Prev,
    NextBatch,
    Group,
    Key,
    Value,
    Put,
    Insert,
    Delete,
    Begin,
    Commit,
    Rollback,
    Emit,
    Length,
    LowerAscii,
    Concat,
    Like,
    Now,
    Random,
    IndexSeek,
    Expand,
    JsonPath,
    JsonOne,
    JsonScalar,
    JsonWrap,
    RowFirst,
    RowNext,
    Col,
    SelEq,
    SelLt,
    SelLe,
    SelGt,
    SelGe,
    SelCount,
    ColCount,
    ColSum,
    ColMin,
    ColMax,
    ColPut,
    ColDelete,
}

use Arg::*;

/// Spec 8.3. The register an instruction writes always comes first.
/// Numbers are grouped by kind, with room for later chapters.
#[rustfmt::skip]
pub const OPS: &[(Op, u8, &str, &[Arg])] = &[
    // control (spec 8.2.1)
    (Op::Nop,        0x00, "nop",          &[]),
    (Op::Halt,       0x01, "halt",         &[]),
    (Op::Jump,       0x02, "jump",         &[Label]),
    (Op::JumpIf,     0x03, "jump_if",      &[Reg, Label]),
    (Op::JumpIfNot,  0x04, "jump_if_not",  &[Reg, Label]),
    (Op::JumpIfNull, 0x05, "jump_if_null", &[Reg, Label]),
    // a counted loop (chapter 11): the one plain backward jump allowed
    (Op::Loop,       0x06, "loop",         &[Reg, Label]),
    // a constraint that fails (chapter 14): a SQLSTATE and a message
    (Op::Fail,       0x07, "fail",         &[Const, Const]),
    // registers and constants (8.2.2), casts (chapter 10)
    (Op::Load,       0x10, "load",         &[Reg, Const]),
    (Op::Move,       0x11, "move",         &[Reg, Reg]),
    (Op::Cast,       0x12, "cast",         &[Reg, Reg]),
    // three-valued logic (8.2.3, chapter 10)
    (Op::And,        0x14, "and",          &[Reg, Reg, Reg]),
    (Op::Or,         0x15, "or",           &[Reg, Reg, Reg]),
    (Op::Not,        0x16, "not",          &[Reg, Reg]),
    // comparison (8.2.3) and arithmetic (8.2.4)
    (Op::Eq,         0x18, "eq",           &[Reg, Reg, Reg]),
    (Op::Ne,         0x19, "ne",           &[Reg, Reg, Reg]),
    (Op::Lt,         0x1a, "lt",           &[Reg, Reg, Reg]),
    (Op::Le,         0x1b, "le",           &[Reg, Reg, Reg]),
    (Op::Gt,         0x1c, "gt",           &[Reg, Reg, Reg]),
    (Op::Ge,         0x1d, "ge",           &[Reg, Reg, Reg]),
    (Op::IsDistinct, 0x1e, "is_distinct",  &[Reg, Reg, Reg]),
    (Op::StartsWith, 0x1f, "starts_with",  &[Reg, Reg, Reg]),
    (Op::Add,        0x20, "add",          &[Reg, Reg, Reg]),
    (Op::Sub,        0x21, "sub",          &[Reg, Reg, Reg]),
    (Op::Mul,        0x22, "mul",          &[Reg, Reg, Reg]),
    (Op::Div,        0x23, "div",          &[Reg, Reg, Reg]),
    (Op::Rem,        0x24, "rem",          &[Reg, Reg, Reg]),
    (Op::Neg,        0x25, "neg",          &[Reg, Reg]),
    // keys and rows (8.2.6)
    (Op::MakeKey,    0x28, "make_key",     &[Reg, Regs]),
    (Op::MakeRow,    0x29, "make_row",     &[Reg, Regs]),
    (Op::Column,     0x2a, "column",       &[Reg, Reg, Num]),
    (Op::KeyColumn,  0x2b, "key_column",   &[Reg, Reg, Num]),
    (Op::DescKey,    0x2c, "desc_key",     &[Reg, Reg]),
    // cursors (8.2.7)
    (Op::Open,       0x30, "open",         &[Cur]),
    (Op::Close,      0x31, "close",        &[Cur]),
    (Op::First,      0x32, "first",        &[Cur, Label]),
    (Op::Last,       0x33, "last",         &[Cur, Label]),
    (Op::SeekGe,     0x34, "seek_ge",      &[Cur, Reg, Label]),
    (Op::SeekLe,     0x35, "seek_le",      &[Cur, Reg, Label]),
    (Op::SeekEq,     0x36, "seek_eq",      &[Cur, Reg, Label]),
    (Op::Next,       0x37, "next",         &[Cur, Label]),
    (Op::Prev,       0x38, "prev",         &[Cur, Label]),
    (Op::Key,        0x39, "key",          &[Reg, Cur]),
    (Op::Value,      0x3a, "value",        &[Reg, Cur]),
    // a hash table's next batch (chapter 15, spec 2.3.2)
    (Op::NextBatch,  0x3b, "next_batch",   &[Cur, Label]),
    // a group table's group for a key (chapter 23, spec 2.3.5): jumps
    // when the group was already there
    (Op::Group,      0x3c, "group",        &[Cur, Reg, Label]),
    // writes (8.2.8)
    (Op::Put,        0x40, "put",          &[Cur, Reg, Reg]),
    (Op::Insert,     0x41, "insert",       &[Cur, Reg, Reg]),
    (Op::Delete,     0x42, "delete",       &[Cur, Reg]),
    // transactions (8.2.9)
    (Op::Begin,      0x48, "begin",        &[Mode]),
    (Op::Commit,     0x49, "commit",       &[]),
    (Op::Rollback,   0x4a, "rollback",     &[]),
    // output (8.2.10)
    (Op::Emit,       0x50, "emit",         &[Regs]),
    // text (8.2.5, chapter 10)
    (Op::Length,     0x58, "length",       &[Reg, Reg]),
    (Op::LowerAscii, 0x59, "lower_ascii",  &[Reg, Reg]),
    (Op::Concat,     0x5a, "concat",       &[Reg, Reg, Reg]),
    (Op::Like,       0x5b, "like",         &[Reg, Reg, Reg]),
    // the host (8.2.13, chapter 10): the only way to the clock and chance
    (Op::Now,        0x60, "now",          &[Reg]),
    (Op::Random,     0x61, "random",       &[Reg]),
    // documents (8.2.12, chapter 16): an item cursor filled by a JSON
    // path, its one item, a JSON scalar as a SQL value, items wrapped
    // in an array
    (Op::JsonPath,   0x68, "json_path",    &[Cur, Reg, Label]),
    (Op::JsonOne,    0x69, "json_one",     &[Reg, Cur, Label]),
    (Op::JsonScalar, 0x6a, "json_scalar",  &[Reg, Reg, Label]),
    (Op::JsonWrap,   0x6b, "json_wrap",    &[Reg, Cur, Num]),
    // intrinsics (spec 9, chapter 14): one instruction with a reference
    // program in the instructions above (`intrinsic.rs`)
    (Op::IndexSeek,  0x70, "index_seek",   &[Cur, Cur, Label]),
    // chapter 17: a vertex's edges, all of them, into a sorter
    (Op::Expand,     0x71, "expand",       &[Cur, Cur, Reg]),
    // Chapter 19: a column cursor (spec 2.3.4, 8.2.15). `first` and
    // `next` move it from group to group of rows; these work on the
    // group's rows that its filters selected, a column at a time.
    (Op::RowFirst,   0x74, "row_first",    &[Cur, Label]),
    (Op::RowNext,    0x75, "row_next",     &[Cur, Label]),
    (Op::Col,        0x76, "col",          &[Reg, Cur, Num]),
    (Op::SelEq,      0x78, "sel_eq",       &[Cur, Num, Reg]),
    (Op::SelLt,      0x79, "sel_lt",       &[Cur, Num, Reg]),
    (Op::SelLe,      0x7a, "sel_le",       &[Cur, Num, Reg]),
    (Op::SelGt,      0x7b, "sel_gt",       &[Cur, Num, Reg]),
    (Op::SelGe,      0x7c, "sel_ge",       &[Cur, Num, Reg]),
    (Op::SelCount,   0x7d, "sel_count",    &[Reg, Cur]),
    (Op::ColCount,   0x80, "col_count",    &[Reg, Cur, Num]),
    (Op::ColSum,     0x81, "col_sum",      &[Reg, Cur, Num]),
    (Op::ColMin,     0x82, "col_min",      &[Reg, Cur, Num]),
    (Op::ColMax,     0x83, "col_max",      &[Reg, Cur, Num]),
    (Op::ColPut,     0x88, "col_put",      &[Cur, Reg, Reg]),
    (Op::ColDelete,  0x89, "col_delete",   &[Cur, Reg]),
];

/// One instruction: an opcode and up to three operand slots, as a Lua 5
/// instruction has its A, B and C fields. Unused slots are zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Instr {
    pub op: Op,
    pub a: [u32; 3],
}

impl Op {
    fn row(self) -> &'static (Op, u8, &'static str, &'static [Arg]) {
        OPS.iter()
            .find(|r| r.0 == self)
            .expect("every Op is in OPS")
    }

    pub fn code(self) -> u8 {
        self.row().1
    }

    pub fn name(self) -> &'static str {
        self.row().2
    }

    pub fn args(self) -> &'static [Arg] {
        self.row().3
    }

    pub fn from_code(code: u8) -> Option<Op> {
        OPS.iter().find(|r| r.1 == code).map(|r| r.0)
    }

    pub fn from_name(name: &str) -> Option<Op> {
        OPS.iter().find(|r| r.2 == name).map(|r| r.0)
    }

    /// Does the instruction write the register in its first operand?
    pub fn writes_reg(self) -> bool {
        self.args().first() == Some(&Reg)
            && !matches!(self, Op::JumpIf | Op::JumpIfNot | Op::JumpIfNull)
    }
}

impl Op {
    /// Chapter 19: the instructions of a column cursor, other than the
    /// `open`, `close`, `first` and `next` every cursor has.
    pub fn is_column(self) -> bool {
        matches!(
            self,
            Op::RowFirst
                | Op::RowNext
                | Op::Col
                | Op::SelEq
                | Op::SelLt
                | Op::SelLe
                | Op::SelGt
                | Op::SelGe
                | Op::SelCount
                | Op::ColCount
                | Op::ColSum
                | Op::ColMin
                | Op::ColMax
                | Op::ColPut
                | Op::ColDelete
        )
    }

    /// The comparison a `sel_*` instruction makes.
    pub fn sel_cmp(self) -> Option<Op> {
        Some(match self {
            Op::SelEq => Op::Eq,
            Op::SelLt => Op::Lt,
            Op::SelLe => Op::Le,
            Op::SelGt => Op::Gt,
            Op::SelGe => Op::Ge,
            _ => return None,
        })
    }

    /// The `sel_*` instruction for a comparison.
    pub fn sel_of(cmp: Op) -> Option<Op> {
        Some(match cmp {
            Op::Eq => Op::SelEq,
            Op::Lt => Op::SelLt,
            Op::Le => Op::SelLe,
            Op::Gt => Op::SelGt,
            Op::Ge => Op::SelGe,
            _ => return None,
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn table_is_consistent() {
        for (i, (op, code, name, args)) in OPS.iter().enumerate() {
            for (op2, code2, name2, _) in &OPS[i + 1..] {
                assert!(op != op2 && code != code2 && name != name2);
            }
            let slots: usize =
                args.iter().map(|a| if *a == Regs { 2 } else { 1 }).sum();
            assert!(slots <= 3, "{name} needs {slots} slots");
            assert_eq!(Op::from_code(*code), Some(*op));
            assert_eq!(Op::from_name(name), Some(*op));
        }
    }
}
