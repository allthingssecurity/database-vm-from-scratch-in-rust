// SQLite's official WASM build on the opfs-sahpool VFS: 10,000 inserts in
// one transaction, then 10,000 inserts in 1,000 transactions of 10.
import sqlite3InitModule from "./node_modules/@sqlite.org/sqlite-wasm/dist/index.mjs";
(async () => {
  try {
    const sqlite3 = await sqlite3InitModule();
    const pool = await sqlite3.installOpfsSAHPoolVfs({ clearOnInit: true });
    const db = new pool.OpfsSAHPoolDb("/bench.db");
    db.exec("PRAGMA synchronous=FULL; CREATE TABLE t(id INTEGER PRIMARY KEY, v TEXT)");
    const v = "x".repeat(100); const out = { version: sqlite3.version.libVersion,
      journal: db.selectValue("PRAGMA journal_mode") };
    const st = db.prepare("INSERT INTO t(v) VALUES (?)");
    let t0 = performance.now();
    db.exec("BEGIN"); for (let i = 0; i < 10000; i++) st.bind(1, v).stepReset(); db.exec("COMMIT");
    out.oneTxnMs = +(performance.now() - t0).toFixed(1);
    t0 = performance.now();
    for (let k = 0; k < 1000; k++) {
      db.exec("BEGIN"); for (let i = 0; i < 10; i++) st.bind(1, v).stepReset(); db.exec("COMMIT");
    }
    out.thousandTxnMs = +(performance.now() - t0).toFixed(1);
    out.rows = db.selectValue("SELECT count(*) FROM t");
    st.finalize(); db.close();
    postMessage(out);
  } catch (e) { postMessage({ error: String(e) }); }
})();
