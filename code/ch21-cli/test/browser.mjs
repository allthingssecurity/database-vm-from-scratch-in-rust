// The browser's door (chapter 21). For each browser, with a fresh profile
// on disk: import WORK/to-browser.db (the file the shell, C and Python
// wrote, exported by `platodb export`), ask questions.sql and later.sql,
// make one write (Ada moves to Porto), and export the file to
// WORK/BROWSER/from-browser.db. run.sh compares the answers with the
// command line's and asks the exported file again from every door.
// It uses chapter 20's pages, server and browser helpers.
import fs from "node:fs";
import path from "node:path";
import { serve } from "../../ch20-browser/test/serve.mjs";
import {
  clean, names, persistent, version,
} from "../../ch20-browser/test/browsers.mjs";

const here = path.dirname(new URL(import.meta.url).pathname);
const work = path.resolve(process.env.WORK || path.join(here, "../work"));
const port = Number(process.env.PORT || 8021);
const read = (f) => fs.readFileSync(path.join(here, "..", f), "utf8");
const server = await serve(port);

for (const n of names()) {
  console.log(`== ${await version(n)}`);
  const out = path.join(work, n);
  const profile = path.join(work, "profiles", n);
  fs.rmSync(profile, { recursive: true, force: true });
  fs.mkdirSync(out, { recursive: true });
  const ctx = await persistent(n, profile);
  await clean(ctx, port, ["social.db"]);
  const page = ctx.pages()[0] || (await ctx.newPage());
  page.on("console", (m) => console.log(`console: ${m.text()}`));
  await page.goto(`http://127.0.0.1:${port}/?name=social.db&sw=0`);
  await page.waitForFunction(() => window.ready && db.role.role === "leader",
    null, { timeout: 30000 });
  const imported = await page.evaluate(async () => {
    const r = await fetch("/work/to-browser.db");
    return db.importFile(new Uint8Array(await r.arrayBuffer()));
  });
  console.log(`import: ${imported.text.trim()}`);
  const sql = async (f, text) => {
    const a = await page.evaluate((t) => db.sql(t), text);
    fs.writeFileSync(path.join(out, f), a.text);
    return a.text;
  };
  await sql("questions.txt", read("questions.sql"));
  await sql("later.txt", read("later.sql"));
  const w = await sql("move.txt",
    "UPDATE users SET city = 'Porto' WHERE id = 100002");
  console.log(`the browser's write: ${w.trim()}`);
  const b64 = await page.evaluate(async () => {
    const b = await db.exportFile();
    let s = "";
    for (let i = 0; i < b.length; i += 0x8000) {
      s += String.fromCharCode(...b.subarray(i, i + 0x8000));
    }
    return btoa(s);
  });
  const file = path.join(out, "from-browser.db");
  fs.writeFileSync(file, Buffer.from(b64, "base64"));
  console.log(`exported ${fs.statSync(file).size} bytes`);
  await ctx.close();
}
server.close();
