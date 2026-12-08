// The IndexedDB fallback (chapter 20), for a browser or a window without
// OPFS (getDirectory() fails), or when the page asks. IndexedDB only
// answers asynchronously, and platodb's reads and writes are synchronous
// calls, so the files live in memory, with the same five methods as a
// synchronous access handle.
// After each request the worker saves the 4 KiB blocks the request
// changed, and the files' sizes, in one IndexedDB transaction, and
// answers the page only when that transaction has completed. A request
// ends between transactions, so what IndexedDB holds is always a state
// some commit left. The cost: the whole database sits in memory.

const BLOCK = 4096;

const done = (req) =>
  new Promise((ok, no) => {
    req.onsuccess = () => ok(req.result);
    req.onerror = () => no(req.error);
  });

class MemoryFile {
  constructor(bytes) {
    this.buf = bytes;
    this.size = bytes.length;
    this.changed = new Set(); // blocks written since the last save
    this.resized = false;
  }
  grow(n) {
    if (n <= this.buf.length) return;
    const b = new Uint8Array(Math.max(n, this.buf.length * 2));
    b.set(this.buf.subarray(0, this.size));
    this.buf = b;
  }
  read(view, { at }) {
    const n = Math.max(0, Math.min(view.length, this.size - at));
    view.set(this.buf.subarray(at, at + n));
    return n;
  }
  write(view, { at }) {
    this.grow(at + view.length);
    this.buf.set(view, at);
    if (at + view.length > this.size) {
      this.size = at + view.length;
      this.resized = true;
    }
    for (let b = Math.floor(at / BLOCK); b * BLOCK < at + view.length; b++) {
      this.changed.add(b);
    }
    return view.length;
  }
  getSize() { return this.size; }
  truncate(n) {
    this.grow(n);
    if (n > this.size) this.buf.fill(0, this.size, n);
    else this.buf.fill(0, n, this.size);
    if (n % BLOCK) this.changed.add(Math.floor(n / BLOCK));
    this.size = n;
    this.resized = true;
  }
  flush() {} // the save after the request is the flush
}

export class MemoryFiles {
  static async load(prefix, names) {
    const req = indexedDB.open(`platodb:${prefix}`, 1);
    req.onupgradeneeded = () => req.result.createObjectStore("blocks");
    const idb = await done(req);
    const files = new Map();
    for (const name of names) {
      const t = idb.transaction("blocks", "readonly").objectStore("blocks");
      const size = (await done(t.get([name, -1]))) || 0;
      const range = IDBKeyRange.bound([name, 0], [name, Infinity]);
      const keys = await done(t.getAllKeys(range));
      const vals = await done(t.getAll(range));
      const bytes = new Uint8Array(size);
      keys.forEach((k, i) => {
        const at = k[1] * BLOCK;
        if (at < size) bytes.set(vals[i].subarray(0, size - at), at);
      });
      files.set(name, new MemoryFile(bytes));
    }
    return new MemoryFiles(idb, files);
  }
  constructor(idb, files) {
    this.idb = idb;
    this.files = files;
  }
  file(name) { return this.files.get(name); }

  // One transaction for every block changed and every size, durable
  // ("strict") where the browser supports the hint.
  async save() {
    const dirty = [...this.files].filter(([, f]) => f.changed.size || f.resized);
    if (!dirty.length) return;
    const t = this.idb.transaction("blocks", "readwrite", { durability: "strict" });
    const s = t.objectStore("blocks");
    for (const [name, f] of dirty) {
      const last = Math.ceil(f.size / BLOCK);
      for (const b of f.changed) {
        if (b < last) s.put(f.buf.slice(b * BLOCK, Math.min((b + 1) * BLOCK, f.size)), [name, b]);
      }
      s.put(f.size, [name, -1]);
      s.delete(IDBKeyRange.bound([name, last], [name, Infinity]));
      f.changed.clear();
      f.resized = false;
    }
    await new Promise((ok, no) => {
      t.oncomplete = ok;
      t.onerror = () => no(t.error);
      t.onabort = () => no(t.error);
    });
  }
}
