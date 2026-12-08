//! A plugin with a bug: its lexer never steps past a space, so any
//! request with a space in it loops for ever.
plato_plugin::export!(compile);

fn compile(_catalog: &str, request: &str) -> Result<String, String> {
    let b = request.as_bytes();
    let (mut i, mut words) = (0, 0);
    while i < b.len() {
        if b[i] == b' ' {
            continue; // the bug: i += 1 is missing
        }
        words += 1;
        i += 1;
    }
    Err(format!("{words} characters and no program"))
}
