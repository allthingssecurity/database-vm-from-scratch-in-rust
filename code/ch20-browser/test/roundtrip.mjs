// One file, both ways (chapter 20). For each browser, with a fresh
// profile on disk: import social.db, the file the native social example
// wrote (WORK/native/social.db); ask queries.sql and one key-value scan;
// then, as the command line would in three runs, write writes.sql, then
// the sign-up of chapter 18 as one transaction made with the JavaScript
// builder; check the file; export it to WORK/BROWSER/social.db. run.sh
// compares every answer and the exported bytes with the native ones.
import fs from "node:fs";
import path from "node:path";
import { serve } from "./serve.mjs";
import { clean, names, persistent, version } from "./browsers.mjs";

const here = path.dirname(new URL(import.meta.url).pathname);
const work = path.resolve(process.env.WORK || path.join(here, "../work"));
const port = Number(process.env.PORT || 8020);
const read = (f) => fs.readFileSync(path.join(here, "..", f), "utf8");
const server = await serve(port);

for (const n of names()) {
  console.log(`== ${await version(n)}`);
  const out = path.join(work, n);
  const profile = path.join(work, "profiles", `${n}-roundtrip`);
  fs.rmSync(profile, { recursive: true, force: true });
  fs.mkdirSync(out, { recursive: true });
  const ctx = await persistent(n, profile);
  await clean(ctx, port, ["social.db"]);
  const page = ctx.pages()[0] || (await ctx.newPage());
  page.on("console", (m) => console.log(`console: ${m.text()}`));
  await page.goto(`http://127.0.0.1:${port}/?name=social.db&sw=0`);
  await page.waitForFunction(() => window.ready && db.role.role === "leader",
    null, { timeout: 30000 });
  const save = (f, a) => fs.writeFileSync(path.join(out, f), a.text);
  const ask = (text) => page.evaluate((t) => db.request(t), text);
  const reopen = async () => {
    await ask("close");
    return ask("open social.db sync=full");
  };
  const role = await page.evaluate(() => db.role);
  console.log(`role ${role.role}, storage ${role.store}`);
  const imported = await page.evaluate(async () => {
    const r = await fetch("/work/native/social.db");
    return db.importFile(new Uint8Array(await r.arrayBuffer()));
  });
  console.log(`import: ${imported.text.trim()}`);
  save("queries.txt", await page.evaluate((t) => db.sql(t), read("queries.sql")));
  save("scan.txt", await ask("kv scan sessions limit 3"));
  await reopen();
  save("writes.txt", await page.evaluate((t) => db.sql(t), read("writes.sql")));
  await reopen();
  // Chapter 18's sign-up (signup.txt), made with the builder.
  const txn = await page.evaluate(async () => {
    const { sql, kv } = platodb;
    const parts = [
      sql("INSERT INTO users VALUES (100001, 'Nova', 'Lisbon', '2026-12-07 00:00:00')"),
      sql("INSERT INTO follows VALUES (100001, 4242, '2026-12-07 09:00:00')"),
      sql(`INSERT INTO profiles VALUES (100001, '{"handle": "nova", "bio": "Rower who likes jazz"}')`),
      kv.put("sessions", "Nv7xQ2mK9pLwR4tYc8bZ1a", 100001, new Date("2026-12-13T00:00:00Z")),
      kv.put("user_sessions", 100001, "Nv7xQ2mK9pLwR4tYc8bZ1a"),
    ];
    const a = await db.transaction(parts);
    return { lines: parts.map((p) => p.line).join("\n") + "\n", text: a.text };
  });
  fs.writeFileSync(path.join(out, "builder.txt"), txn.lines);
  save("txn.txt", txn);
  save("check.txt", await page.evaluate(() => db.check()));
  const b64 = await page.evaluate(async () => {
    const b = await db.exportFile();
    let s = "";
    for (let i = 0; i < b.length; i += 0x8000) {
      s += String.fromCharCode(...b.subarray(i, i + 0x8000));
    }
    return btoa(s);
  });
  fs.writeFileSync(path.join(out, "social.db"), Buffer.from(b64, "base64"));
  console.log(`exported ${fs.statSync(path.join(out, "social.db")).size} bytes`);
  const st = await page.evaluate(() => db.status());
  console.log(`the module's memory after all this: ${st.memory} bytes`);
  await ctx.close();
}
server.close();
