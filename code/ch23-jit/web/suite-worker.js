// Chapter 20's suite worker with chapter 23's JIT: the same files and
// the same module, built with the feature `jit`, which imports four
// more functions. platodb writes each program it compiles as a
// WebAssembly module; this browser's engine compiles that to machine
// code, and the instance imports platodb's own memory, where the
// registers' slots are.
const enc = new TextEncoder();
const dec = new TextDecoder();
let wasm;
let error = "";
const bytes = (p, n) => new Uint8Array(wasm.exports.memory.buffer, p, n);
const none = () => -1;
// Modules, and instances' run functions, by number.
const held = new Map();
let next = 1;
const keep = (x) => { held.set(next, x); return next++; };
const guard = (f) => (...a) => {
  try { return f(...a); } catch (e) { error = String(e); return -1; }
};
const imports = {
  platodb: {
    file_open: none, file_read: none, file_write: none, file_size: none,
    file_truncate: none, file_flush: none,
    last_error(p, cap) {
      const b = enc.encode(error).slice(0, cap);
      bytes(p, b.length).set(b);
      return b.length;
    },
    host_now: () => Date.now() * 1000,
    host_random: () => crypto.getRandomValues(new Uint32Array(1))[0],
    host_log(p, n) { console.error(dec.decode(bytes(p, n))); },
    // A copy of the bytes: the module must not see later writes there.
    jit_compile: guard((p, n) =>
      keep(new WebAssembly.Module(bytes(p, n).slice()))),
    jit_instance: guard((m) => keep(new WebAssembly.Instance(held.get(m),
      { env: { memory: wasm.exports.memory } }).exports.run)),
    jit_enter: guard((i, pc, base) => held.get(i)(pc, base)),
    jit_free(h) { held.delete(h); },
  },
};

onmessage = async (e) => {
  try {
    const after = { always: 0, off: -1 }[e.data] ?? Number(e.data);
    const names = await (await fetch("/conformance/index.json")).json();
    const parts = [];
    for (const name of names) {
      const b = new Uint8Array(await (await fetch(`/conformance/${name}`)).arrayBuffer());
      parts.push(enc.encode(`${name}\n${b.length}\n`), b);
    }
    const total = parts.reduce((n, p) => n + p.length, 0);
    const { instance } = await WebAssembly.instantiateStreaming(
      fetch("./pkg/platodb-suite-jit.wasm"), imports);
    wasm = instance;
    wasm.exports.pdb_jit(after);
    const at = wasm.exports.pdb_buffer(total);
    let off = 0;
    for (const p of parts) { bytes(at + off, p.length).set(p); off += p.length; }
    const n = wasm.exports.pdb_suite(total);
    const out = dec.decode(bytes(wasm.exports.pdb_buffer(n), n));
    const cut = out.indexOf("--\n");
    postMessage({
      files: names.length,
      summary: out.slice(0, cut),
      transcript: out.slice(cut + 3),
    });
  } catch (e) {
    postMessage({ error: String(e) });
  }
};
