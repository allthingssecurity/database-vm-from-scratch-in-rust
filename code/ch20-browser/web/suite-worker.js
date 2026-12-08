// The conformance suite in a browser (chapter 20): fetch every file of
// /conformance/, hand them to pkg/platodb-suite.wasm in one buffer (name,
// length, bytes), and post back the summary and the transcript, the same
// text the native `platodb-conformance` prints and writes.
const enc = new TextEncoder();
const dec = new TextDecoder();
let wasm;
const bytes = (p, n) => new Uint8Array(wasm.exports.memory.buffer, p, n);
const none = () => -1;
const imports = {
  platodb: {
    // The suite's databases live in memory; no file is ever opened here.
    file_open: none, file_read: none, file_write: none, file_size: none,
    file_truncate: none, file_flush: none, last_error: () => 0,
    host_now: () => Date.now() * 1000,
    host_random: () => crypto.getRandomValues(new Uint32Array(1))[0],
    host_log(p, n) { console.error(dec.decode(bytes(p, n))); },
  },
};

try {
  const names = await (await fetch("/conformance/index.json")).json();
  const parts = [];
  for (const name of names) {
    const b = new Uint8Array(await (await fetch(`/conformance/${name}`)).arrayBuffer());
    parts.push(enc.encode(`${name}\n${b.length}\n`), b);
  }
  const total = parts.reduce((n, p) => n + p.length, 0);
  const { instance } = await WebAssembly.instantiateStreaming(
    fetch("./pkg/platodb-suite.wasm"), imports);
  wasm = instance;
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
