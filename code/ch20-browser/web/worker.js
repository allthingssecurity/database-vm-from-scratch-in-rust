// platodb's dedicated worker (chapter 20). One worker per tab. The tab
// whose worker holds the Web Lock "platodb:NAME" is the leader: its
// worker owns the database's files in the Origin Private File System
// (OPFS) and runs every request, its own tab's and the other tabs'. The
// other workers are followers: they pass their tab's requests to the
// leader over a BroadcastChannel and wait for the answers.
//
// Only opening is asynchronous. The leader opens a synchronous access
// handle on each file (the database and its WAL) before platodb starts;
// after that, platodb's reads, writes and flushes are plain function
// calls on those handles, made from inside the WebAssembly module.
// Where OPFS is missing (getDirectory() fails), or the page asks for
// it, the files live in memory and every request's flushed pages go to
// IndexedDB before the answer does (see idb.js).

import { MemoryFiles } from "./idb.js";

const enc = new TextEncoder();
const dec = new TextDecoder();
const tab = crypto.randomUUID();

let config;            // { name, sync, store, now, seed } from the page
let wasm;              // the instance of platodb.wasm
let files = [];        // file number -> { name, h }: h is the handle
let lastError = "";
let role = "starting"; // "follower", then "leader" once the lock is ours
let store;             // "opfs" or "idb"
let mem;               // the MemoryFiles of the IndexedDB fallback
let broken = "";       // set if the module trapped: platodb panicked
let chan;              // the BroadcastChannel to the other tabs' workers
let seq = 0;
const pending = new Map(); // a follower's requests the leader has not answered
const served = new Map();  // the leader's answers by request id, for resends
let queue = Promise.resolve(); // the leader runs one message at a time
let forwarded = 0;     // requests this leader ran for other tabs
let retries = 0;       // createSyncAccessHandle tries that found a handle open

// The module's memory as bytes. Made afresh for every call: the memory
// grows, and a grown memory has a new buffer.
const bytes = (p, n) => new Uint8Array(wasm.exports.memory.buffer, p, n);

function fail(e) {
  lastError = e && e.name ? `${e.name}: ${e.message}` : String(e);
  return -1;
}

// What platodb calls (spec 13.1.4): every function returns at once.
const imports = {
  platodb: {
    file_open(p, n) {
      const name = dec.decode(bytes(p, n));
      return files.findIndex((f) => f.name === name);
    },
    file_read(f, p, n, at) {
      try {
        const got = files[f].h.read(bytes(p, n), { at });
        if (got !== n) throw new Error(`read ${got} of ${n} bytes at ${at}`);
        return 0;
      } catch (e) { return fail(e); }
    },
    file_write(f, p, n, at) {
      try {
        const put = files[f].h.write(bytes(p, n), { at });
        if (put !== n) throw new Error(`wrote ${put} of ${n} bytes at ${at}`);
        return 0;
      } catch (e) { return fail(e); }
    },
    file_size(f) {
      try { return files[f].h.getSize(); } catch (e) { return fail(e); }
    },
    file_truncate(f, n) {
      try { files[f].h.truncate(n); return 0; } catch (e) { return fail(e); }
    },
    file_flush(f) {
      try { files[f].h.flush(); return 0; } catch (e) { return fail(e); }
    },
    last_error(p, cap) {
      const b = enc.encode(lastError).subarray(0, cap);
      bytes(p, b.length).set(b);
      return b.length;
    },
    host_now: () => Date.now() * 1000,
    host_random: () => crypto.getRandomValues(new Uint32Array(1))[0],
    host_log(p, n) { console.error(dec.decode(bytes(p, n))); },
  },
};

// One request into the module and its answer out, through the buffer.
function call(text) {
  if (broken) return { ok: false, text: broken };
  try {
    const b = enc.encode(text);
    bytes(wasm.exports.pdb_buffer(b.length), b.length).set(b);
    const n = wasm.exports.pdb_request(b.length);
    const out = dec.decode(bytes(wasm.exports.pdb_buffer(n), n));
    return { ok: out[0] === "0", text: out.slice(2) };
  } catch (e) {
    // A panic in platodb is a trap here: the module's state is lost.
    broken = `platodb stopped (${e}): reload the page`;
    return { ok: false, text: broken };
  }
}

function openArgs() {
  let a = `open ${config.name} sync=${config.sync || "full"}`;
  if (config.now) a += ` now=${config.now}`;
  if (config.seed) a += ` seed=${config.seed}`;
  return a;
}

// The leader's files: a handle on the database and one on its WAL.
// createSyncAccessHandle fails while another handle is open on the file;
// a tab that has just closed may not have let go yet, so try again for a
// while.
async function openFiles() {
  const names = [config.name, config.name + "-wal"];
  if (store === "idb") {
    mem = await MemoryFiles.load(config.name, names);
    files = names.map((name) => ({ name, h: mem.file(name) }));
    return;
  }
  const dir = await navigator.storage.getDirectory();
  files = [];
  for (const name of names) {
    const fh = await dir.getFileHandle(name, { create: true });
    for (let i = 0; ; i++) {
      try {
        files.push({ name, h: await fh.createSyncAccessHandle() });
        break;
      } catch (e) {
        // Chromium and Firefox say NoModificationAllowedError, WebKit
        // InvalidStateError.
        const busy = ["NoModificationAllowedError", "InvalidStateError"];
        if (!busy.includes(e.name) || i === 50) throw e;
        retries++;
        await new Promise((r) => setTimeout(r, 100));
      }
    }
  }
}

// After a request, the IndexedDB fallback saves what was flushed; the
// answer goes back only once IndexedDB says it is stored.
async function run(text) {
  const a = call(text);
  if (mem) await mem.save();
  return a;
}

// The leader's messages, from its own tab and the others, one after the
// other: an export's close, read and open must not interleave with a
// request.
function serve(m) {
  const p = queue.then(() => serveNow(m));
  queue = p.catch(() => {});
  return p;
}

async function serveNow(m) {
  switch (m.op) {
    case "request":
      return run(m.text);
    case "export": {
      // Spec 4.12: a checkpoint (closing does one), then one file.
      const c = await run("close");
      if (!c.ok) return c;
      const h = files[0].h;
      const out = new Uint8Array(h.getSize());
      h.read(out, { at: 0 });
      const o = await run(openArgs());
      return { ok: o.ok, text: o.text, bytes: out };
    }
    case "import": {
      const c = await run("close");
      if (!c.ok) return c;
      const [db, wal] = files.map((f) => f.h);
      db.truncate(0);
      db.write(m.bytes, { at: 0 });
      wal.truncate(0);
      db.flush();
      wal.flush();
      return run(openArgs());
    }
    case "status":
      // memory: the module's linear memory in bytes, which only grows.
      return { ok: true, role, store, tab, forwarded, retries,
        memory: wasm.exports.memory.buffer.byteLength };
    default:
      return { ok: false, text: `unknown op ${m.op}` };
  }
}

async function becomeLeader() {
  await openFiles();
  const o = await run(openArgs());
  role = "leader";
  postMessage({ type: "role", role, store, retries, text: o.text, ok: o.ok });
  chan.postMessage({ type: "leader", tab });
  // What this tab asked while it was a follower is now ours to run.
  for (const [id, p] of pending) {
    pending.delete(id);
    serve(p.msg).then((a) => postMessage({ type: "answer", id: p.pageId, answer: a }));
  }
}

// Messages between workers: requests to the leader, answers to their
// tab, and a new leader's greeting, on which followers send again what
// is still unanswered (it went to a leader that has gone).
async function onChannel(e) {
  const m = e.data;
  if (m.type === "req" && role === "leader") {
    // A follower sends again what a leader that went away left
    // unanswered; one that was run already is answered from memory.
    if (!served.has(m.id)) {
      forwarded++;
      served.set(m.id, serve(m.msg));
    }
    if (served.size > 1000) served.delete(served.keys().next().value);
    const a = await served.get(m.id);
    chan.postMessage({ type: "res", to: m.from, id: m.id, answer: a });
  } else if (m.type === "res" && m.to === tab) {
    const p = pending.get(m.id);
    if (p) {
      pending.delete(m.id);
      postMessage({ type: "answer", id: p.pageId, answer: m.answer });
    }
  } else if (m.type === "leader" && role !== "leader") {
    for (const [id, p] of pending) {
      chan.postMessage({ type: "req", from: tab, id, msg: p.msg });
    }
  }
}

async function start(c) {
  config = c;
  store = c.store === "idb" ? "idb" : "opfs";
  if (store === "opfs") {
    try {
      const d = await navigator.storage.getDirectory();
      const probe = await d.getFileHandle(c.name, { create: true });
      if (typeof probe.createSyncAccessHandle !== "function") store = "idb";
    } catch (e) {
      store = "idb"; // no OPFS here
    }
  }
  const src = new URL(c.module || "./pkg/platodb.wasm", import.meta.url);
  const { instance } = await WebAssembly.instantiateStreaming(fetch(src), imports);
  wasm = instance;
  chan = new BroadcastChannel(`platodb:${c.name}`);
  chan.onmessage = onChannel;
  role = "follower";
  postMessage({ type: "role", role, store });
  // The lock is held until this worker ends: when its tab closes, the
  // browser releases it and the next tab in line becomes the leader.
  navigator.locks.request(`platodb:${c.name}`, async () => {
    try {
      await becomeLeader();
    } catch (e) {
      postMessage({ type: "role", role: "failed", store, ok: false, text: String(e) });
    }
    await new Promise(() => {});
  });
}

onmessage = async (e) => {
  const m = e.data;
  if (m.op === "start") return start(m.config);
  if (role === "leader" || m.op === "status") {
    const a = await serve(m);
    postMessage({ type: "answer", id: m.id, answer: a });
    return;
  }
  const id = `${tab}:${seq++}`;
  pending.set(id, { pageId: m.id, msg: m });
  chan.postMessage({ type: "req", from: tab, id, msg: m });
};
