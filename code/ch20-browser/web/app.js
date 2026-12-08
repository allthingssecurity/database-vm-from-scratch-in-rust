// The demo page of chapter 20: the social app of chapter 18 in a tab.
// URL options: ?name=FILE (social.db), ?store=idb (the IndexedDB
// fallback even where OPFS exists), ?sync=off, ?now=ts:N&seed=N (a fixed
// host, for tests that compare files), ?sw=0 (no service worker).
import * as platodb from "./platodb.js";

const q = new URLSearchParams(location.search);
const name = q.get("name") || "social.db";
const $ = (id) => document.getElementById(id);
const show = (a) => ($("out").textContent = a.text ?? String(a));

// The page, the worker and the module are cached by a service worker, so
// the app opens without a network; the data is in OPFS already.
if ("serviceWorker" in navigator && q.get("sw") !== "0") {
  navigator.serviceWorker.register("./sw.js").catch(() => {});
}

// Persistence must be asked for by the page (the method does not exist
// in workers). Browsers grant it by their own rules, often silently;
// Firefox asks the user, so the answer may take a while or never come:
// nothing waits for it.
let persisted = "not answered yet";
navigator.storage?.persist?.().then(
  (p) => { persisted = window.persisted = p; if (window.db) status(db.role); },
  () => {},
);

const db = await platodb.open(name, {
  store: q.get("store") || "auto",
  sync: q.get("sync") || "full",
  now: q.get("now") || "",
  seed: q.get("seed") || "",
});
function status(r) {
  $("status").textContent =
    `${name}: this tab is the ${r.role}; storage ${r.store}; persisted ${persisted}`;
}
status(db.role);
db.onRoleChange(status);
window.platodb = platodb;
window.db = db;
window.persisted = persisted;
window.ready = true;

const signature = await (await fetch("./signature.sql")).text();
$("run").onclick = async () => show(await db.sql($("sql").value));
$("signature").onclick = async () => show(await db.sql(signature));
$("check").onclick = async () => show(await db.check());
$("load").onclick = async () => {
  const r = await fetch("/work/native/social.db");
  if (!r.ok) return show("no /work/native/social.db: run run.sh first");
  show(await db.importFile(new Uint8Array(await r.arrayBuffer())));
};
$("signup").onclick = async () => {
  const { sql, kv } = platodb;
  show(await db.transaction([
    sql("INSERT INTO users VALUES (100001, 'Nova', 'Lisbon', '2026-12-07 00:00:00')"),
    sql("INSERT INTO follows VALUES (100001, 4242, '2026-12-07 09:00:00')"),
    sql(`INSERT INTO profiles VALUES (100001, '{"handle": "nova", "bio": "Rower who likes jazz"}')`),
    kv.put("sessions", "Nv7xQ2mK9pLwR4tYc8bZ1a", 100001, new Date("2026-12-13T00:00:00Z")),
    kv.put("user_sessions", 100001, "Nv7xQ2mK9pLwR4tYc8bZ1a"),
  ]));
};
$("export").onclick = async () => {
  const b = await db.exportFile();
  const a = document.createElement("a");
  a.href = URL.createObjectURL(new Blob([b]));
  a.download = name;
  a.click();
};
$("import").onchange = async (e) => {
  const f = e.target.files[0];
  if (f) show(await db.importFile(new Uint8Array(await f.arrayBuffer())));
};
