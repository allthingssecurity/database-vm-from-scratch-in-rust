//! platodb's JIT (chapter 23): verified bytecode to WebAssembly
//! (`codegen`), and, natively, wasmtime to turn that WebAssembly into
//! machine code with its Cranelift compiler and run it (`Native`). In a
//! browser the same modules run in the browser's own engine
//! (`platodb-web`, feature `jit`), so there is one code generator for
//! both worlds.
//!
//! `from_env` reads PLATODB_JIT: `off`, `always` (compile before the
//! first instruction, as the tests do), a number of instructions after
//! which a program is compiled, or `on` for the default, `AFTER`.
#![forbid(unsafe_code)]

pub mod codegen;
#[cfg(all(feature = "native", not(target_family = "wasm")))]
pub mod diff;

pub use codegen::{Wasm, compile};

/// After how many instructions of one program, over all its runs, the
/// JIT compiles it when PLATODB_JIT does not say. On the Linux lab VM
/// compiling sum.pasm paid for itself after 38,145 and 37,420
/// instructions in two runs (`cost --time`, chapter 23.12): 40,000.
/// Chapter 24's faster interpreter (24.10) moved that to 58,632 to
/// 60,569 in five runs (median 59,005): 60,000.
pub const AFTER: u64 = 60_000;

/// The tier PLATODB_JIT asks for: None for `off`; an error for a value
/// that is none of `off`, `on`, `always` or a number.
pub fn tier_from(var: Option<&str>) -> Result<Option<u64>, String> {
    Ok(match var {
        None | Some("on") | Some("") => Some(AFTER),
        Some("off") => None,
        Some("always") => Some(0),
        Some(n) => Some(n.parse::<u64>().map_err(|_| {
            format!("PLATODB_JIT is off, on, always or a number, not '{n}'")
        })?),
    })
}

#[cfg(all(feature = "native", not(target_family = "wasm")))]
mod native {
    use super::*;
    use platodb_vm::jit::{self, Code, Engine, Module, Plan, Tier};
    use platodb_vm::program::Program;
    use std::sync::Arc;
    use wasmtime::{Config, Instance, Memory, MemoryType, Store, TypedFunc};

    /// wasmtime 51 with Cranelift: WebAssembly to machine code.
    pub struct Native {
        engine: wasmtime::Engine,
    }

    impl Native {
        pub fn new() -> Result<Native, String> {
            let engine = wasmtime::Engine::new(&Config::new())
                .map_err(|e| e.to_string())?;
            Ok(Native { engine })
        }
    }

    struct NativeModule {
        engine: wasmtime::Engine,
        module: wasmtime::Module,
        bytes: usize,
        ops: usize,
    }

    struct NativeCode {
        store: Store<()>,
        memory: Memory,
        run: TypedFunc<(i32, i32), i32>,
    }

    impl Engine for Native {
        fn name(&self) -> &'static str {
            "wasmtime (Cranelift)"
        }

        fn compile(
            &self,
            p: &Program,
            plan: &Plan,
        ) -> Result<Arc<dyn Module>, String> {
            let w = compile(p, plan);
            let module = wasmtime::Module::new(&self.engine, &w.bytes)
                .map_err(|e| format!("{e:#}"))?;
            Ok(Arc::new(NativeModule {
                engine: self.engine.clone(),
                module,
                bytes: w.bytes.len(),
                ops: w.ops,
            }))
        }
    }

    impl Module for NativeModule {
        fn instance(&self, p: &Program) -> Result<Box<dyn Code>, String> {
            let e = |e: wasmtime::Error| format!("{e:#}");
            let mut store = Store::new(&self.engine, ());
            let size = jit::slot(p.regs.len()) as u64;
            let pages = size.div_ceil(65536).max(1);
            let ty = MemoryType::new(pages as u32, None).map_err(e)?;
            let memory = Memory::new(&mut store, ty).map_err(e)?;
            let instance =
                Instance::new(&mut store, &self.module, &[memory.into()])
                    .map_err(e)?;
            let run = instance
                .get_typed_func::<(i32, i32), i32>(&mut store, "run")
                .map_err(e)?;
            Ok(Box::new(NativeCode { store, memory, run }))
        }

        fn wasm_bytes(&self) -> usize {
            self.bytes
        }

        fn wasm_ops(&self) -> usize {
            self.ops
        }
    }

    impl Code for NativeCode {
        fn enter(&mut self, pc: usize) -> Result<usize, String> {
            let exit = self
                .run
                .call(&mut self.store, (pc as i32, 0))
                .map_err(|e| format!("{e:#}"))?;
            Ok(exit as usize)
        }

        fn slots(&mut self) -> &mut [u8] {
            self.memory.data_mut(&mut self.store)
        }
    }

    /// The native engine, made once for the process.
    pub fn engine() -> Result<&'static Native, String> {
        static E: std::sync::OnceLock<Result<&'static Native, String>> =
            std::sync::OnceLock::new();
        E.get_or_init(|| Native::new().map(|n| &*Box::leak(Box::new(n))))
            .clone()
    }

    /// Every run of this process tiers up after `after` instructions of
    /// its program (None: never).
    pub fn install(after: Option<u64>) -> Result<(), String> {
        let tier = match after {
            None => None,
            Some(after) => Some(Tier {
                engine: engine()?,
                after,
            }),
        };
        platodb_vm::jit::set_tier(tier);
        Ok(())
    }

    /// PLATODB_JIT, as `tier_from` reads it, installed; and
    /// PLATODB_TRACE=jit.
    pub fn from_env() -> Result<(), String> {
        let var = std::env::var("PLATODB_JIT").ok();
        install(tier_from(var.as_deref())?)?;
        let trace = std::env::var("PLATODB_TRACE")
            .is_ok_and(|v| v.split(',').any(|t| t == "jit"));
        platodb_vm::jit::set_trace(trace);
        Ok(())
    }
}

#[cfg(all(feature = "native", not(target_family = "wasm")))]
pub use native::{Native, engine, from_env, install};
