//! The plugin's half of platodb's plugin ABI (spec 13.8.1). A plugin
//! writes one function, `fn(catalog, request) -> Result<program,
//! message>`, and `export!` turns it into the three functions the host
//! calls. The host copies both texts into the plugin's memory (through
//! `plugin_alloc`), calls `plugin_compile` with where they are, and
//! reads the answer from where the result says: its address in the high
//! 32 bits, its length in the low 32.

/// The ABI this crate speaks; the host refuses another.
pub const ABI: i32 = 1;

/// Room for `len` bytes that the host will fill. Never freed: the
/// instance lives for one request and is thrown away whole.
pub fn alloc(len: i32) -> i32 {
    let room = vec![0u8; len.max(0) as usize].leak();
    room.as_mut_ptr() as usize as i32
}

fn text<'a>(at: i32, len: i32) -> &'a str {
    // SAFETY: the host wrote `len` bytes at `at`, in room plugin_alloc
    // gave it, and never touches them again during this call.
    let b = unsafe {
        core::slice::from_raw_parts(at as usize as *const u8, len as usize)
    };
    core::str::from_utf8(b).unwrap_or("")
}

/// Calls the plugin's function and packs its answer: `ok` and a
/// program, or `error` and a message, each after a newline.
pub fn answer(
    texts: (i32, i32, i32, i32),
    compile: fn(&str, &str) -> Result<String, String>,
) -> i64 {
    let (cp, cl, rp, rl) = texts;
    let out = match compile(text(cp, cl), text(rp, rl)) {
        Ok(program) => format!("ok\n{program}"),
        Err(msg) => format!("error\n{msg}"),
    };
    let b = out.into_bytes().leak();
    ((b.as_ptr() as usize as i64) << 32) | b.len() as i64
}

/// The three exports, around the plugin's compile function.
#[macro_export]
macro_rules! export {
    ($compile:path) => {
        #[unsafe(no_mangle)]
        pub extern "C" fn plugin_abi() -> i32 {
            $crate::ABI
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn plugin_alloc(len: i32) -> i32 {
            $crate::alloc(len)
        }

        #[unsafe(no_mangle)]
        pub extern "C" fn plugin_compile(
            cp: i32,
            cl: i32,
            rp: i32,
            rl: i32,
        ) -> i64 {
            $crate::answer((cp, cl, rp, rl), $compile)
        }
    };
}
