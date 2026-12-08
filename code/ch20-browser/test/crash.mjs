// The browser killed while it commits (chapter 20). For each browser, a
// profile on disk and the database crash.db in its OPFS. Each round:
// start the browser, open the page (its worker recovers the database),
// check that every insert the page was told had committed is there and
// nothing else is missing, run `check`, then insert rows one commit at
// a time, each answer reported to this script, until the script kills
// every process of the browser with SIGKILL after a random wait. KILLS
// rounds (default 20), waits from SEED (default 20). STORE=idb runs the
// same against the IndexedDB fallback.
import fs from "node:fs";
import path from "node:path";
import { execSync } from "node:child_process";
import { serve } from "./serve.mjs";
import { clean, names, persistent, version } from "./browsers.mjs";

const here = path.dirname(new URL(import.meta.url).pathname);
const work = path.resolve(process.env.WORK || path.join(here, "../work"));
const port = Number(process.env.PORT || 8020);
const kills = Number(process.env.KILLS || 20);
const store = process.env.STORE || "auto";
const server = await serve(port);
let bad = 0;

// SplitMix64, as platodb's tests use it: the waits are the same each run.
let state = BigInt(process.env.SEED || 20);
function next() {
  state = (state + 0x9e3779b97f4a7c15n) & 0xffffffffffffffffn;
  let z = state;
  z = ((z ^ (z >> 30n)) * 0xbf58476d1ce4e5b9n) & 0xffffffffffffffffn;
  z = ((z ^ (z >> 27n)) * 0x94d049bb133111ebn) & 0xffffffffffffffffn;
  return z ^ (z >> 31n);
}

// On Windows, PowerShell lists the processes (there is no ps).
function processes() {
  const cmd = process.platform === "win32"
    ? "powershell -NoProfile -Command \"Get-CimInstance Win32_Process | " +
      "ForEach-Object { '{0} {1} {2}' -f $_.ProcessId, $_.ParentProcessId, $_.CommandLine }\""
    : "ps -A -o pid=,ppid=,command=";
  return execSync(cmd, { maxBuffer: 1 << 26 }).toString().split(/\r?\n/);
}

// Every process whose command line names the profile, and their
// children: the browser and everything it started.
function pids(profile) {
  const rows = processes().map((l) => l.trim().match(/^(\d+)\s+(\d+)\s+(.*)$/)).filter(Boolean);
  const set = new Set(rows.filter((r) => r[3].includes(profile)).map((r) => r[1]));
  for (let grew = true; grew; ) {
    grew = false;
    for (const r of rows) {
      if (set.has(r[2]) && !set.has(r[1])) { set.add(r[1]); grew = true; }
    }
  }
  return [...set].map(Number);
}

for (const n of names()) {
  console.log(`== ${await version(n)}, store ${store}, ${kills} kills`);
  const profile = path.join(work, "profiles", `${n}-crash-${store}`);
  fs.rmSync(profile, { recursive: true, force: true });
  let acked = 0;
  let total = { rows: 0, killed: 0, max: 0 };
  for (let round = 0; round <= kills; round++) {
    const ctx = await persistent(n, profile);
    if (round === 0) await clean(ctx, port, ["crash.db"]);
    const page = ctx.pages()[0] || (await ctx.newPage());
    await page.exposeFunction("ack", (i) => { acked = Math.max(acked, i); });
    await page.goto(`http://127.0.0.1:${port}/?name=crash.db&sw=0&store=${store}`);
    await page.waitForFunction(() => window.ready && db.role.role === "leader",
      null, { timeout: 30000 });
    const opened = (await page.evaluate(() => db.role.text)).trim().split("\n")[0];
    if (round === 0) {
      await page.evaluate(() => db.sql("CREATE TABLE c (id int PRIMARY KEY, v text)"));
    }
    const a = await page.evaluate(() => db.sql("SELECT count(*), max(id) FROM c"));
    const m = a.text.match(/\((\d+), (\d+|NULL)\)/);
    const count = Number(m[1]);
    const max = m[2] === "NULL" ? 0 : Number(m[2]);
    const chk = (await page.evaluate(() => db.check())).text.trim().split("\n").pop();
    const ok = count === max && max >= acked && /: ok,/.test(chk);
    if (!ok) bad++;
    console.log(`round ${round}: ${opened}; rows ${count}, max id ${max}, ` +
      `acknowledged ${acked}${ok ? "" : " LOST OR DAMAGED"}; ${chk}`);
    if (round === kills) { total.max = max; await ctx.close(); break; }
    // Insert until killed. Each answer is acknowledged to this script.
    page.evaluate(async (from) => {
      for (let i = from; ; i++) {
        const r = await db.sql(`INSERT INTO c VALUES (${i}, 'row ${i}')`);
        if (!r.ok) break;
        await window.ack(i);
      }
    }, max + 1).catch(() => {});
    const wait = 200 + Number(next() % 800n);
    await new Promise((r) => setTimeout(r, wait));
    const ps = pids(profile);
    for (const pid of ps) { try { process.kill(pid, "SIGKILL"); } catch {} }
    total.killed++;
    if (round === 0) console.log(`killed ${ps.length} processes of ${n}`);
    await ctx.close().catch(() => {});
  }
  console.log(`${n}: ${total.killed} kills, ${total.max} rows at the end, ` +
    `${bad ? "FAILURES" : "every acknowledged insert present, every check ok"}`);
}
server.close();
process.exit(bad ? 1 : 0);
