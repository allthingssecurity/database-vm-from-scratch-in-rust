// Write 10,000 x 4 KiB blocks through a FileSystemSyncAccessHandle,
// flush() after every 100, and report the time.
(async () => {
  try {
    const root = await navigator.storage.getDirectory();
    const fh = await root.getFileHandle("probe.bin", { create: true });
    if (typeof fh.createSyncAccessHandle !== "function") {
      postMessage({ sync: false, error: "no createSyncAccessHandle" }); return;
    }
    const h = await fh.createSyncAccessHandle();
    h.truncate(0);
    const buf = new Uint8Array(4096).fill(7);
    const t0 = performance.now(); let flushMs = 0;
    for (let i = 0; i < 10000; i++) {
      h.write(buf, { at: i * 4096 });
      if ((i + 1) % 100 === 0) { const f = performance.now(); h.flush(); flushMs += performance.now() - f; }
    }
    const ms = performance.now() - t0;
    const size = h.getSize();
    const r0 = performance.now(); const rb = new Uint8Array(4096);
    for (let i = 0; i < 10000; i++) h.read(rb, { at: i * 4096 });
    const readMs = performance.now() - r0;
    h.close();
    postMessage({ sync: true, ms: +ms.toFixed(1), flushMs: +flushMs.toFixed(1),
      flushes: 100, size, readMs: +readMs.toFixed(1),
      persisted: await navigator.storage.persisted?.() });
  } catch (e) { postMessage({ error: String(e) }); }
})();
