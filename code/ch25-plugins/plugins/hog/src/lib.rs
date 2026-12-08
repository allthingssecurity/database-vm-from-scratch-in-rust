//! A plugin that asks for a gigabyte of memory, as a parser might that
//! trusted a length read from its input.
plato_plugin::export!(compile);

fn compile(_catalog: &str, request: &str) -> Result<String, String> {
    let n = std::hint::black_box(1usize << 30);
    let mut buf = vec![0u8; n];
    buf[request.len()] = 1;
    Err(format!("{} bytes", std::hint::black_box(buf).len()))
}
