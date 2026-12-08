// Two tabs, one database (chapter 20). Tab A opens tabs.db and becomes
// the leader; tab B opens it too and stays a follower. Both insert 100
// rows at the same time, one statement per request. Then a third worker
// tries to open the database file itself, which the browser refuses
// while the leader holds its handle. Then tab A closes: tab B takes over
// as the leader, finds all 200 rows, and inserts 50 more. The file is
// checked after each step.
import fs from "node:fs";
import path from "node:path";
import { serve } from "./serve.mjs";
import { clean, names, persistent, version } from "./browsers.mjs";

const here = path.dirname(new URL(import.meta.url).pathname);
const work = path.resolve(process.env.WORK || path.join(here, "../work"));
const port = Number(process.env.PORT || 8020);
const url = `http://127.0.0.1:${port}/?name=tabs.db&sw=0`;
const server = await serve(port);
let bad = 0;

const role = (p) => p.evaluate(() => db.role.role);
const leader = (p) =>
  p.waitForFunction(() => db.role.role === "leader", null, { timeout: 30000 });
const sql = async (p, text) => {
  const a = await p.evaluate((t) => db.sql(t), text);
  return a.text.trim();
};
// n inserts, one request each, from this tab.
const insert = (p, tab, from, n) =>
  p.evaluate(async ([tab, from, n]) => {
    let failed = 0;
    for (let i = from; i < from + n; i++) {
      const a = await db.sql(`INSERT INTO t VALUES (${i}, '${tab}')`);
      if (!a.ok) failed++;
    }
    return failed;
  }, [tab, from, n]);

for (const n of names()) {
  console.log(`== ${await version(n)}`);
  const profile = path.join(work, "profiles", `${n}-tabs`);
  fs.rmSync(profile, { recursive: true, force: true });
  const ctx = await persistent(n, profile);
  await clean(ctx, port, ["tabs.db"]);
  const a = ctx.pages()[0] || (await ctx.newPage());
  await a.goto(url);
  await a.waitForFunction(() => window.ready);
  await leader(a);
  console.log(`tab A: ${await role(a)}`);
  console.log(await sql(a, "CREATE TABLE t (id int PRIMARY KEY, tab text)"));
  const b = await ctx.newPage();
  await b.goto(url);
  await b.waitForFunction(() => window.ready);
  console.log(`tab B: ${await role(b)}`);
  const failed = await Promise.all([insert(a, "A", 1, 100), insert(b, "B", 101, 100)]);
  console.log(`inserts that failed: A ${failed[0]}, B ${failed[1]}`);
  console.log(await sql(b, "SELECT tab, count(*), min(id), max(id) FROM t GROUP BY tab"));
  const sa = await a.evaluate(() => db.status());
  console.log(`tab A ran ${sa.forwarded} requests for other tabs`);
  // A third worker, in tab B, goes around the lock and asks for the
  // file itself.
  const third = await b.evaluate(() => new Promise((ok) => {
    const src = `(async () => {
      try {
        const d = await navigator.storage.getDirectory();
        const f = await d.getFileHandle("tabs.db");
        const h = await f.createSyncAccessHandle();
        h.close();
        postMessage("opened the file");
      } catch (e) { postMessage(e.name + ": " + e.message); }
    })();`;
    const w = new Worker(URL.createObjectURL(new Blob([src], { type: "text/javascript" })));
    w.onmessage = (e) => { ok(e.data); w.terminate(); };
  }));
  console.log(`a third worker opening tabs.db: ${third}`);
  let c = await sql(a, "SELECT count(*) FROM t");
  console.log(`after it: ${c.split("\n")[1]} rows`);
  console.log(`check: ${(await a.evaluate(() => db.check())).text.trim().split("\n").pop()}`);
  // Tab A closes; B's worker gets the lock and opens the files.
  await a.close();
  await leader(b);
  const sb = await b.evaluate(() => db.status());
  console.log(`tab A closed; tab B: ${sb.role} (${sb.retries} retries for the handles)`);
  console.log(`B's open: ${(await b.evaluate(() => db.role.text)).trim().replace(/\n/g, "; ")}`);
  console.log(`inserts that failed: B ${await insert(b, "B", 201, 50)}`);
  c = await sql(b, "SELECT tab, count(*), min(id), max(id) FROM t GROUP BY tab");
  console.log(c);
  const chk = (await b.evaluate(() => db.check())).text.trim().split("\n");
  console.log(`check: ${chk.join("; ")}`);
  if (!/: ok, 251 keys/.test(chk.join("\n"))) bad++;
  await ctx.close();
}
server.close();
process.exit(bad ? 1 : 0);
