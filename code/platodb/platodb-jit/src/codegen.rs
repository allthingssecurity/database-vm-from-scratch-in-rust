//! Verified bytecode to one WebAssembly function (spec 13.6).
//!
//! The function is `run(entry, base) -> pc`. `base` is where the header
//! and the register slots start in the memory the module imports; `entry`
//! is the instruction to start at, always the first of a block; the
//! result is the instruction to hand back to the interpreter.
//!
//! WebAssembly has no `goto`: control flow is nested blocks and loops,
//! and a branch may only leave an enclosing one. So the function is one
//! loop around one block per block of the program, nested so that the
//! end of the k-th block is where the k-th block's code starts:
//!
//! ```text
//! loop $dispatch
//!   block $B2  block $B1  block $B0  block $bad
//!     local.get $pc
//!     br_table ...            ; entry: to the block of $pc
//!   end  (hand $pc back)
//!   end  code of block 0      ; falls through into block 1
//!   end  code of block 1      ; `br $B2` jumps forward to block 2
//!   end  code of block 2      ; a jump back: $pc = target, br $dispatch
//! end
//! ```
//!
//! Falling through and jumping forward cost nothing; only a jump back
//! (`next`, `loop`) goes through the `br_table` again. Every jump target
//! starts a block, so it has its own `$B`.

use platodb_format::Value;
use platodb_vm::jit::{self, Plan};
use platodb_vm::op::Op;
use platodb_vm::program::{Program, Type};
use std::borrow::Cow;
use wasm_encoder::{
    BlockType, CodeSection, EntityType, ExportKind, ExportSection, Function,
    FunctionSection, ImportSection, Instruction as I, MemArg, MemArgTarget,
    MemoryType, Module, TypeSection, ValType,
};

/// A compiled program: the module's bytes, and how many WebAssembly
/// instructions its functions hold.
pub struct Wasm {
    pub bytes: Vec<u8>,
    pub ops: usize,
}

/// The canonical NaN of spec 2.1.4, the only NaN a register holds.
const CANON: i64 = 0x7ff8_0000_0000_0000;
/// 2^63 as a float: the range of `cast` from float to int.
const LIMIT: f64 = 9_223_372_036_854_775_808.0;

// The function's parameters and locals.
const ENTRY: u32 = 0;
const BASE: u32 = 1;
const PC: u32 = 2;
const FUEL: u32 = 3;
const STEPS: u32 = 4;
const BLOCKS: u32 = 5;
const X: u32 = 6;
const Y: u32 = 7;
const R: u32 = 8;
const FX: u32 = 9;
const FY: u32 = 10;
const FR: u32 = 11;
const T: u32 = 12;
const U: u32 = 13;

/// The function index of `fkey`, which `run` calls.
const FKEY: u32 = 0;

pub fn compile(p: &Program, plan: &Plan) -> Wasm {
    let mut types = TypeSection::new();
    types
        .ty()
        .function([ValType::I32, ValType::I32], [ValType::I32]);
    types.ty().function([ValType::F64], [ValType::I64]);
    let mut imports = ImportSection::new();
    // The memory is the host's: wasmtime's natively, the database
    // module's own in a browser (so it is the same memory there).
    let memory = MemoryType {
        minimum: 1,
        maximum: None,
        memory64: false,
        shared: false,
        page_size_log2: None,
    };
    imports.import("env", "memory", EntityType::Memory(memory));
    let mut funcs = FunctionSection::new();
    funcs.function(1);
    funcs.function(0);
    let mut exports = ExportSection::new();
    exports.export("run", ExportKind::Func, 1);
    let mut g = Gen {
        p,
        plan,
        f: Function::new([(1, ValType::I64)]),
        ops: 0,
        depth: 0,
        index: Vec::new(),
    };
    g.fkey();
    let fkey = std::mem::replace(
        &mut g.f,
        Function::new([
            (1, ValType::I32),
            (6, ValType::I64),
            (3, ValType::F64),
            (2, ValType::I32),
        ]),
    );
    g.run();
    let mut code = CodeSection::new();
    code.function(&fkey);
    code.function(&g.f);
    let mut m = Module::new();
    m.section(&types)
        .section(&imports)
        .section(&funcs)
        .section(&exports)
        .section(&code);
    Wasm {
        bytes: m.finish(),
        ops: g.ops,
    }
}

struct Gen<'a> {
    p: &'a Program,
    plan: &'a Plan,
    f: Function,
    ops: usize,
    /// Blocks and ifs open inside the current block's code.
    depth: u32,
    /// The leaders, in order: leader `index[k]` has block `$Bk`.
    index: Vec<usize>,
}

fn mem(offset: usize, align: u32) -> MemArg {
    MemArg {
        offset: offset as u64,
        align,
        target: MemArgTarget::Memory(0),
        ordering: None,
    }
}

impl Gen<'_> {
    fn op(&mut self, i: I) {
        self.ops += 1;
        self.f.instruction(&i);
    }

    /// `fkey(f64) -> i64`: a float as a number whose signed order is the
    /// order of spec 3.2.1 (NaN last, -0.0 equal to 0.0): the order the
    /// interpreter's `key_cmp` uses.
    fn fkey(&mut self) {
        self.op(I::LocalGet(0));
        self.op(I::LocalGet(0));
        self.op(I::F64Ne);
        self.op(I::If(BlockType::Result(ValType::I64)));
        self.op(I::I64Const(CANON));
        self.op(I::Else);
        self.op(I::LocalGet(0));
        self.op(I::F64Const(0.0.into()));
        self.op(I::F64Eq);
        self.op(I::If(BlockType::Result(ValType::I64)));
        self.op(I::I64Const(0));
        self.op(I::Else);
        self.op(I::LocalGet(0));
        self.op(I::I64ReinterpretF64);
        self.op(I::End);
        self.op(I::End);
        // Rust's f64::total_cmp: flip the other bits of a negative.
        self.op(I::LocalTee(1));
        self.op(I::LocalGet(1));
        self.op(I::I64Const(63));
        self.op(I::I64ShrS);
        self.op(I::I64Const(1));
        self.op(I::I64ShrU);
        self.op(I::I64Xor);
        self.op(I::End);
    }

    fn run(&mut self) {
        let n = self.p.code.len();
        self.index = (0..n).filter(|&i| self.plan.leader[i]).collect();
        let m = self.index.len() as u32;
        for (local, at) in [(FUEL, jit::FUEL), (STEPS, jit::STEPS)] {
            self.op(I::LocalGet(BASE));
            self.op(I::I64Load(mem(at as usize, 3)));
            self.op(I::LocalSet(local));
        }
        self.op(I::LocalGet(BASE));
        self.op(I::I64Load(mem(jit::BLOCKS as usize, 3)));
        self.op(I::LocalSet(BLOCKS));
        self.op(I::LocalGet(ENTRY));
        self.op(I::LocalSet(PC));
        self.op(I::Loop(BlockType::Empty));
        for _ in 0..=m {
            self.op(I::Block(BlockType::Empty));
        }
        // The entry: each leader to its block, anything else to $bad.
        let mut k = 0;
        let targets: Vec<u32> = (0..n)
            .map(|i| {
                if self.plan.leader[i] {
                    k += 1;
                    k
                } else {
                    0
                }
            })
            .collect();
        self.op(I::LocalGet(PC));
        self.op(I::BrTable(Cow::Owned(targets), 0));
        self.op(I::End);
        self.exit_pc();
        for k in 0..self.index.len() {
            self.op(I::End);
            self.block(k);
        }
        // Past the last instruction: hand back the end (halt).
        self.exit(n);
        self.op(I::End);
        self.op(I::Unreachable);
        self.op(I::End);
    }

    /// The code of block `k`.
    fn block(&mut self, k: usize) {
        let start = self.index[k];
        let end = self.plan.end[start];
        self.depth = 0;
        let cur = k;
        if !self.plan.compiled[start] {
            self.exit(start);
            return;
        }
        // Charge the whole block, check the fuel once (spec 13.6).
        let len = (end - start) as i64;
        self.add(STEPS, len);
        self.add(BLOCKS, 1);
        self.op(I::LocalGet(FUEL));
        self.op(I::I64Const(len));
        self.op(I::I64Sub);
        self.op(I::LocalTee(FUEL));
        self.op(I::I64Const(0));
        self.op(I::I64LtS);
        self.op(I::If(BlockType::Empty));
        self.exit(start);
        self.op(I::End);
        for i in start..end {
            self.instr(cur, i);
        }
    }

    fn add(&mut self, local: u32, n: i64) {
        self.op(I::LocalGet(local));
        self.op(I::I64Const(n));
        self.op(I::I64Add);
        self.op(I::LocalSet(local));
    }

    /// Hand instruction `pc` back: the counts out, and return.
    fn exit(&mut self, pc: usize) {
        self.save();
        self.op(I::I32Const(pc as i32));
        self.op(I::Return);
    }

    fn exit_pc(&mut self) {
        self.save();
        self.op(I::LocalGet(PC));
        self.op(I::Return);
    }

    fn save(&mut self) {
        for (local, at) in [
            (FUEL, jit::FUEL),
            (STEPS, jit::STEPS),
            (BLOCKS, jit::BLOCKS),
        ] {
            self.op(I::LocalGet(BASE));
            self.op(I::LocalGet(local));
            self.op(I::I64Store(mem(at as usize, 3)));
        }
    }

    /// A jump from block `cur` to instruction `t` (a leader): forward,
    /// a branch out to the end of its block; back, through the loop.
    fn jump(&mut self, cur: usize, t: usize) {
        let k = self.index.binary_search(&t).expect("targets lead");
        if k > cur {
            self.op(I::Br((k - cur - 1) as u32 + self.depth));
        } else {
            self.op(I::I32Const(t as i32));
            self.op(I::LocalSet(PC));
            let to_loop = (self.index.len() - cur - 1) as u32 + self.depth;
            self.op(I::Br(to_loop));
        }
    }

    /// Jump if the i32 on the stack is not zero.
    fn jump_if(&mut self, cur: usize, t: usize) {
        self.op(I::If(BlockType::Empty));
        self.depth += 1;
        self.jump(cur, t);
        self.depth -= 1;
        self.op(I::End);
    }

    fn flag(&mut self, r: u32) {
        self.op(I::LocalGet(BASE));
        self.op(I::I32Load(mem(jit::slot(r as usize), 2)));
    }

    /// The low 32 bits of a value: a bool's 0 or 1.
    fn val32(&mut self, r: u32) {
        self.op(I::LocalGet(BASE));
        self.op(I::I32Load(mem(jit::slot(r as usize) + 8, 2)));
    }

    fn val64(&mut self, r: u32) {
        self.op(I::LocalGet(BASE));
        self.op(I::I64Load(mem(jit::slot(r as usize) + 8, 3)));
    }

    fn valf(&mut self, r: u32) {
        self.op(I::LocalGet(BASE));
        self.op(I::F64Load(mem(jit::slot(r as usize) + 8, 3)));
    }

    /// The value of `r` as a number in key order (floats through fkey).
    fn key(&mut self, r: u32) {
        if self.ty(r) == Type::Float {
            self.valf(r);
            self.op(I::Call(FKEY));
        } else {
            self.val64(r);
        }
    }

    fn ty(&self, r: u32) -> Type {
        self.p.regs[r as usize].ty
    }

    /// Flag of `r` from the i32 on the stack... as a local first, so
    /// that the address goes below it.
    fn set_flag_local(&mut self, r: u32, local: u32) {
        self.op(I::LocalGet(BASE));
        self.op(I::LocalGet(local));
        self.op(I::I32Store(mem(jit::slot(r as usize), 2)));
    }

    fn set_flag(&mut self, r: u32, v: i32) {
        self.op(I::LocalGet(BASE));
        self.op(I::I32Const(v));
        self.op(I::I32Store(mem(jit::slot(r as usize), 2)));
    }

    /// The i64 in `local` as `r`'s value, and `r` not NULL.
    fn set_i64(&mut self, r: u32, local: u32) {
        self.op(I::LocalGet(BASE));
        self.op(I::LocalGet(local));
        self.op(I::I64Store(mem(jit::slot(r as usize) + 8, 3)));
        self.set_flag(r, 1);
    }

    /// The float in `local` as `r`'s value: a NaN as the canonical one
    /// (spec 2.1.4), as the interpreter stores it.
    fn set_f64(&mut self, r: u32, local: u32) {
        self.op(I::LocalGet(BASE));
        self.op(I::LocalGet(local));
        self.op(I::I64ReinterpretF64);
        self.op(I::I64Const(CANON));
        self.op(I::LocalGet(local));
        self.op(I::LocalGet(local));
        self.op(I::F64Eq);
        self.op(I::Select);
        self.op(I::I64Store(mem(jit::slot(r as usize) + 8, 3)));
        self.set_flag(r, 1);
    }

    /// `if` both operands are values (else the result is NULL): leaves
    /// an open `else` branch for the caller, closed by `end_values`.
    fn both_values(&mut self, a: u32, b: u32, c: Option<u32>) {
        self.flag(b);
        if let Some(c) = c {
            self.flag(c);
            self.op(I::I32And);
        }
        self.op(I::I32Eqz);
        self.op(I::If(BlockType::Empty));
        self.set_flag(a, 0);
        self.op(I::Else);
        self.depth += 1;
    }

    fn end_values(&mut self) {
        self.depth -= 1;
        self.op(I::End);
    }

    /// Hand `i` back if the i32 on the stack is not zero.
    fn bail_if(&mut self, i: usize) {
        self.op(I::If(BlockType::Empty));
        self.exit(i);
        self.op(I::End);
    }

    fn instr(&mut self, cur: usize, i: usize) {
        let ins = self.p.code[i];
        let [a, b, c] = ins.a;
        match ins.op {
            Op::Nop => {}
            Op::Jump => self.jump(cur, a as usize),
            Op::JumpIf | Op::JumpIfNot => {
                self.flag(a);
                self.val32(a);
                self.op(I::I32And);
                if ins.op == Op::JumpIfNot {
                    self.op(I::I32Eqz);
                }
                self.jump_if(cur, b as usize);
            }
            Op::JumpIfNull => {
                self.flag(a);
                self.op(I::I32Eqz);
                self.jump_if(cur, b as usize);
            }
            // Spec 8.2.1: while the counter is above 0, count it down
            // and jump.
            Op::Loop => {
                self.flag(a);
                self.op(I::If(BlockType::Empty));
                self.val64(a);
                self.op(I::I64Const(0));
                self.op(I::I64GtS);
                self.op(I::If(BlockType::Empty));
                self.op(I::LocalGet(BASE));
                self.val64(a);
                self.op(I::I64Const(1));
                self.op(I::I64Sub);
                self.op(I::I64Store(mem(jit::slot(a as usize) + 8, 3)));
                self.depth += 2;
                self.jump(cur, b as usize);
                self.depth -= 2;
                self.op(I::End);
                self.op(I::End);
            }
            Op::Load => {
                let bits = match &self.p.consts[b as usize] {
                    Value::Null => {
                        self.set_flag(a, 0);
                        return;
                    }
                    Value::Bool(v) => i64::from(*v),
                    Value::Int(v) | Value::Timestamp(v) => *v,
                    Value::Float(f) if f.is_nan() => CANON,
                    Value::Float(f) => f.to_bits() as i64,
                    v => unreachable!("compiles() takes no {v}"),
                };
                self.op(I::I64Const(bits));
                self.op(I::LocalSet(R));
                self.set_i64(a, R);
            }
            Op::Move => self.copy(a, b),
            Op::Cast if self.ty(a) == self.ty(b) => self.copy(a, b),
            Op::Not => {
                self.flag(b);
                self.op(I::LocalSet(T));
                self.op(I::LocalGet(BASE));
                self.op(I::I64Const(1));
                self.val64(b);
                self.op(I::I64Sub);
                self.op(I::I64Store(mem(jit::slot(a as usize) + 8, 3)));
                self.set_flag_local(a, T);
            }
            Op::And | Op::Or => self.logic(ins.op, a, b, c),
            Op::Eq | Op::Ne | Op::Lt | Op::Le | Op::Gt | Op::Ge => {
                self.flag(b);
                self.flag(c);
                self.op(I::I32And);
                self.op(I::LocalSet(T));
                self.op(I::LocalGet(BASE));
                self.key(b);
                self.key(c);
                self.op(match ins.op {
                    Op::Eq => I::I64Eq,
                    Op::Ne => I::I64Ne,
                    Op::Lt => I::I64LtS,
                    Op::Le => I::I64LeS,
                    Op::Gt => I::I64GtS,
                    _ => I::I64GeS,
                });
                self.op(I::I64ExtendI32U);
                self.op(I::I64Store(mem(jit::slot(a as usize) + 8, 3)));
                self.set_flag_local(a, T);
            }
            // Never NULL: two NULLs are not distinct (spec 11.3).
            Op::IsDistinct => {
                self.flag(b);
                self.op(I::LocalSet(T));
                self.flag(c);
                self.op(I::LocalSet(U));
                self.op(I::LocalGet(BASE));
                self.op(I::LocalGet(T));
                self.op(I::LocalGet(U));
                self.op(I::I32Ne);
                self.op(I::LocalGet(T));
                self.op(I::LocalGet(U));
                self.op(I::I32And);
                self.key(b);
                self.key(c);
                self.op(I::I64Ne);
                self.op(I::I32And);
                self.op(I::I32Or);
                self.op(I::I64ExtendI32U);
                self.op(I::I64Store(mem(jit::slot(a as usize) + 8, 3)));
                self.set_flag(a, 1);
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div | Op::Rem
                if self.ty(b) == Type::Int =>
            {
                self.both_values(a, b, Some(c));
                self.val64(b);
                self.op(I::LocalSet(X));
                self.val64(c);
                self.op(I::LocalSet(Y));
                self.int_arith(ins.op, i);
                self.set_i64(a, R);
                self.end_values();
            }
            Op::Add | Op::Sub | Op::Mul | Op::Div => {
                self.both_values(a, b, Some(c));
                self.valf(b);
                self.op(I::LocalSet(FX));
                self.valf(c);
                self.op(I::LocalSet(FY));
                self.float_arith(ins.op, i);
                self.set_f64(a, FR);
                self.end_values();
            }
            Op::Neg if self.ty(b) == Type::Int => {
                self.both_values(a, b, None);
                self.val64(b);
                self.op(I::LocalTee(X));
                self.op(I::I64Const(i64::MIN));
                self.op(I::I64Eq);
                self.bail_if(i);
                self.op(I::I64Const(0));
                self.op(I::LocalGet(X));
                self.op(I::I64Sub);
                self.op(I::LocalSet(R));
                self.set_i64(a, R);
                self.end_values();
            }
            // Flips the sign bit only (spec 11.5); a NaN stays canonical.
            Op::Neg => {
                self.both_values(a, b, None);
                self.valf(b);
                self.op(I::F64Neg);
                self.op(I::LocalSet(FR));
                self.set_f64(a, FR);
                self.end_values();
            }
            // Spec 11.6: to the nearest double, ties to even.
            Op::Cast if self.ty(b) == Type::Int => {
                self.both_values(a, b, None);
                self.val64(b);
                self.op(I::F64ConvertI64S);
                self.op(I::LocalSet(FR));
                self.set_f64(a, FR);
                self.end_values();
            }
            // Spec 11.6: to the nearest integer, ties to even; out of
            // range (NaN too) is the interpreter's 22003.
            Op::Cast => {
                self.both_values(a, b, None);
                self.valf(b);
                self.op(I::F64Nearest);
                self.op(I::LocalTee(FR));
                self.op(I::F64Const((-LIMIT).into()));
                self.op(I::F64Ge);
                self.op(I::LocalGet(FR));
                self.op(I::F64Const(LIMIT.into()));
                self.op(I::F64Lt);
                self.op(I::I32And);
                self.op(I::I32Eqz);
                self.bail_if(i);
                self.op(I::LocalGet(FR));
                self.op(I::I64TruncF64S);
                self.op(I::LocalSet(R));
                self.set_i64(a, R);
                self.end_values();
            }
            op => unreachable!("{} is not compiled", op.name()),
        }
    }

    fn copy(&mut self, a: u32, b: u32) {
        self.op(I::LocalGet(BASE));
        self.val64(b);
        self.op(I::I64Store(mem(jit::slot(a as usize) + 8, 3)));
        self.flag(b);
        self.op(I::LocalSet(T));
        self.set_flag_local(a, T);
    }

    /// Three-valued AND and OR (spec 11.2). For AND: false if either is
    /// false, true if both are true, else NULL; OR the other way round.
    fn logic(&mut self, op: Op, a: u32, b: u32, c: u32) {
        let decided = |g: &mut Gen, r: u32| {
            g.flag(r);
            g.val32(r);
            if op == Op::And {
                g.op(I::I32Const(1));
                g.op(I::I32Xor);
            }
            g.op(I::I32And);
        };
        decided(self, b);
        decided(self, c);
        self.op(I::I32Or);
        self.op(I::LocalSet(T));
        self.flag(b);
        self.flag(c);
        self.op(I::I32And);
        self.op(I::LocalGet(T));
        self.op(I::I32Or);
        self.op(I::LocalSet(U));
        self.op(I::LocalGet(BASE));
        self.op(I::LocalGet(T));
        if op == Op::And {
            self.op(I::I32Const(1));
            self.op(I::I32Xor);
        }
        self.op(I::I64ExtendI32U);
        self.op(I::I64Store(mem(jit::slot(a as usize) + 8, 3)));
        self.set_flag_local(a, U);
    }

    /// x op y into R, for ints in X and Y; an overflow or a division by
    /// zero hands the instruction back (spec 11.5), before any store.
    fn int_arith(&mut self, op: Op, i: usize) {
        match op {
            Op::Add | Op::Sub => {
                self.op(I::LocalGet(X));
                self.op(I::LocalGet(Y));
                self.op(if op == Op::Add { I::I64Add } else { I::I64Sub });
                self.op(I::LocalSet(R));
                // Overflow: the sign of the result is wrong. For x + y,
                // when x and y both differ in sign from it; for x - y,
                // when x differs from y and from the result.
                let pairs = if op == Op::Add {
                    [(X, R), (Y, R)]
                } else {
                    [(X, Y), (X, R)]
                };
                for (p, q) in pairs {
                    self.op(I::LocalGet(p));
                    self.op(I::LocalGet(q));
                    self.op(I::I64Xor);
                }
                self.op(I::I64And);
                self.op(I::I64Const(0));
                self.op(I::I64LtS);
                self.bail_if(i);
            }
            Op::Mul => {
                self.op(I::LocalGet(Y));
                self.op(I::I64Const(-1));
                self.op(I::I64Eq);
                self.op(I::If(BlockType::Empty));
                self.op(I::LocalGet(X));
                self.op(I::I64Const(i64::MIN));
                self.op(I::I64Eq);
                self.bail_if(i);
                self.op(I::I64Const(0));
                self.op(I::LocalGet(X));
                self.op(I::I64Sub);
                self.op(I::LocalSet(R));
                self.op(I::Else);
                self.op(I::LocalGet(X));
                self.op(I::LocalGet(Y));
                self.op(I::I64Mul);
                self.op(I::LocalSet(R));
                // Divided back by y it must give x, or it wrapped.
                self.op(I::LocalGet(Y));
                self.op(I::I64Eqz);
                self.op(I::I32Eqz);
                self.op(I::If(BlockType::Empty));
                self.op(I::LocalGet(R));
                self.op(I::LocalGet(Y));
                self.op(I::I64DivS);
                self.op(I::LocalGet(X));
                self.op(I::I64Ne);
                self.bail_if(i);
                self.op(I::End);
                self.op(I::End);
            }
            _ => {
                self.op(I::LocalGet(Y));
                self.op(I::I64Eqz);
                self.bail_if(i);
                if op == Op::Div {
                    self.op(I::LocalGet(X));
                    self.op(I::I64Const(i64::MIN));
                    self.op(I::I64Eq);
                    self.op(I::LocalGet(Y));
                    self.op(I::I64Const(-1));
                    self.op(I::I64Eq);
                    self.op(I::I32And);
                    self.bail_if(i);
                }
                self.op(I::LocalGet(X));
                self.op(I::LocalGet(Y));
                // WebAssembly's rem_s of -2^63 by -1 is 0, as is ours.
                self.op(if op == Op::Div {
                    I::I64DivS
                } else {
                    I::I64RemS
                });
                self.op(I::LocalSet(R));
            }
        }
    }

    /// x op y into FR, for floats in FX and FY, with PostgreSQL's
    /// checks (spec 11.5): any that fails hands the instruction back.
    fn float_arith(&mut self, op: Op, i: usize) {
        if op == Op::Div {
            self.op(I::LocalGet(FY));
            self.op(I::F64Const(0.0.into()));
            self.op(I::F64Eq);
            self.op(I::LocalGet(FX));
            self.op(I::LocalGet(FX));
            self.op(I::F64Eq);
            self.op(I::I32And);
            self.bail_if(i);
        }
        self.op(I::LocalGet(FX));
        self.op(I::LocalGet(FY));
        self.op(match op {
            Op::Add => I::F64Add,
            Op::Sub => I::F64Sub,
            Op::Mul => I::F64Mul,
            _ => I::F64Div,
        });
        self.op(I::LocalSet(FR));
        // Overflow: an infinity from finite operands.
        let inf = |g: &mut Gen, l: u32| {
            g.op(I::LocalGet(l));
            g.op(I::F64Abs);
            g.op(I::F64Const(f64::INFINITY.into()));
            g.op(I::F64Eq);
        };
        inf(self, FR);
        inf(self, FX);
        self.op(I::I32Eqz);
        self.op(I::I32And);
        inf(self, FY);
        self.op(I::I32Eqz);
        self.op(I::I32And);
        self.bail_if(i);
        // Underflow: zero from a product or quotient that is not.
        if matches!(op, Op::Mul | Op::Div) {
            self.op(I::LocalGet(FR));
            self.op(I::F64Const(0.0.into()));
            self.op(I::F64Eq);
            self.op(I::LocalGet(FX));
            self.op(I::F64Const(0.0.into()));
            self.op(I::F64Ne);
            self.op(I::I32And);
            if op == Op::Mul {
                self.op(I::LocalGet(FY));
                self.op(I::F64Const(0.0.into()));
                self.op(I::F64Ne);
            } else {
                inf(self, FY);
                self.op(I::I32Eqz);
            }
            self.op(I::I32And);
            self.bail_if(i);
        }
    }
}
