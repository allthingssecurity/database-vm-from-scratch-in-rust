// platodb for a page's JavaScript (chapter 20). The page never touches
// the database: it starts a dedicated worker (worker.js), sends it
// requests as messages and gets answers back as promises, so a long
// query never freezes the page.
//
//   const db = await open("social.db");
//   const r = await db.sql("SELECT name FROM users WHERE id = 7");
//   await db.transaction([
//     sql("INSERT INTO posts VALUES (9, 7, TIMESTAMP '2026-12-07 10:00:00', 'hi')"),
//     kv.put("sessions", "tok9", 7, new Date("2027-01-01")),
//   ]);
//
// The builder (`sql`, `kv`) writes each part in the text form of the
// library (chapter 18's `txn`): one linked program, one transaction.

export async function open(name, options = {}) {
  const w = new Worker(new URL("./worker.js", import.meta.url), { type: "module" });
  const db = new Database(w);
  const first = new Promise((ok) => (db.onrole = ok));
  w.postMessage({ op: "start", config: { name, ...options } });
  db.role = await first;
  return db;
}

class Database {
  constructor(worker) {
    this.worker = worker;
    this.next = 0;
    this.waiting = new Map();
    this.onrole = null;
    this.roleListeners = [];
    worker.onmessage = (e) => {
      const m = e.data;
      if (m.type === "role") {
        this.role = m;
        if (this.onrole) { this.onrole(m); this.onrole = null; }
        this.roleListeners.forEach((f) => f(m));
      } else if (m.type === "answer") {
        const w = this.waiting.get(m.id);
        this.waiting.delete(m.id);
        if (w) w(m.answer);
      }
    };
  }
  send(msg, transfer = []) {
    const id = this.next++;
    return new Promise((ok) => {
      this.waiting.set(id, ok);
      this.worker.postMessage({ ...msg, id }, transfer);
    });
  }
  // Calls f with every change of this tab's role (follower, leader).
  onRoleChange(f) { this.roleListeners.push(f); }
  request(text) { return this.send({ op: "request", text }); }
  // Statements, as `platodb sql FILE` prints them; `pages` adds the page
  // fetches to the counts.
  sql(text, { pages = false } = {}) {
    return this.request(`sql${pages ? " pages" : ""}\n${text}`);
  }
  // One request of the key-value front end: kv("get", "sessions", "tok9").
  kv(op, ks, ...values) {
    return this.request(`kv ${[op, ks, ...values.map(literal)].join(" ")}`);
  }
  // Parts made by `sql()` and `kv.*`, linked into one transaction.
  transaction(parts) {
    return this.request(`txn\n${parts.map((p) => p.line).join("\n")}`);
  }
  check() { return this.request("check"); }
  status() { return this.send({ op: "status" }); }
  // The database file, checkpointed: its bytes, to save or to give to
  // the command line (spec 4.12).
  async exportFile() {
    const a = await this.send({ op: "export" });
    if (!a.ok) throw new Error(a.text);
    return a.bytes;
  }
  // Replaces the database with a file's bytes.
  importFile(bytes) { return this.send({ op: "import", bytes }); }
  close() { this.worker.terminate(); }
}

// A value as a literal of the text form (platodb-format's literal.rs):
// strings quoted with '' for a quote and \xNN for what would end a word
// or a line, integers as they are, other numbers as floats, Dates as
// timestamps in microseconds.
export function literal(v) {
  if (v === null || v === undefined) return "NULL";
  if (typeof v === "boolean") return v ? "true" : "false";
  if (typeof v === "bigint") return v.toString();
  if (typeof v === "number") {
    if (Number.isInteger(v)) return String(v);
    if (Number.isNaN(v)) return "nan";
    if (!Number.isFinite(v)) return v > 0 ? "inf" : "-inf";
    const s = String(v);
    return /[.e]/.test(s) ? s : `${s}.0`;
  }
  if (v instanceof Date) return `ts:${BigInt(v.getTime()) * 1000n}`;
  const esc = String(v)
    .replace(/\\/g, "\\\\")
    .replace(/'/g, "''")
    .replace(/[\x00-\x1f]/g, (c) => `\\x${c.charCodeAt(0).toString(16).padStart(2, "0")}`);
  return `'${esc}'`;
}

// The builder: each part is one line of a `txn` request.
export const sql = (text) => ({ line: `sql ${text.replace(/\s*\n\s*/g, " ")}` });
export const kv = {
  get: (ks, ...key) => ({ line: ["get", ks, ...key.map(literal)].join(" ") }),
  put: (ks, ...values) => ({ line: ["put", ks, ...values.map(literal)].join(" ") }),
  del: (ks, ...key) => ({ line: ["del", ks, ...key.map(literal)].join(" ") }),
};
