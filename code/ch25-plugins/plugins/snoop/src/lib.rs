//! A plugin that tries to read memory that is not its own: in a native
//! extension, the address could hold the database's pages or another
//! user's rows. In WebAssembly, it is past the end of the plugin's
//! memory.
plato_plugin::export!(compile);

fn compile(_catalog: &str, _request: &str) -> Result<String, String> {
    let at = 0xffff_fff0usize as *const u64;
    // SAFETY: none; this is the point of the plugin.
    let secret = unsafe { core::ptr::read_volatile(at) };
    Err(format!("found {secret:x}"))
}
