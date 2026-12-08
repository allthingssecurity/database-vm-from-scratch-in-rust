// A Firefox private window (chapter 20). Firefox gave private windows no
// OPFS (getDirectory() threw SecurityError), and then the worker falls
// back to IndexedDB. With the preference that makes every window
// private, open the page, show what OPFS says and which storage the
// worker took, write and read, check the file; then restart the browser
// on the same profile and look for the data. Firefox only.
import fs from "node:fs";
import path from "node:path";
import { serve } from "./serve.mjs";
import { names, persistent, version } from "./browsers.mjs";

const here = path.dirname(new URL(import.meta.url).pathname);
const work = path.resolve(process.env.WORK || path.join(here, "../work"));
const port = Number(process.env.PORT || 8020);
if (!names().includes("firefox")) {
  console.log("(Firefox only, and Firefox is not in BROWSERS)");
  process.exit(0);
}
const server = await serve(port);
console.log(`== ${await version("firefox")}, every window private`);
const profile = path.join(work, "profiles", "firefox-private");
fs.rmSync(profile, { recursive: true, force: true });
const ctx = await persistent("firefox", profile, {
  firefoxUserPrefs: { "browser.privatebrowsing.autostart": true },
});
const page = ctx.pages()[0] || (await ctx.newPage());
await page.goto(`http://127.0.0.1:${port}/?name=private.db&sw=0`);
await page.waitForFunction(() => window.ready && db.role.role === "leader");
const opfs = await page.evaluate(() => navigator.storage.getDirectory()
  .then(() => "OPFS is there", (e) => `${e.name}: ${e.message}`));
console.log(`navigator.storage.getDirectory(): ${opfs}`);
console.log(await page.textContent("#status"));
const a = await page.evaluate(() => db.sql(
  "CREATE TABLE notes (id int PRIMARY KEY, body text);" +
  "INSERT INTO notes VALUES (1, 'written in a private window'), (2, 'gone when it closes');" +
  "SELECT body FROM notes ORDER BY id"));
console.log(a.text.trim());
console.log((await page.evaluate(() => db.check())).text.trim().split("\n").pop());
await ctx.close();
// A private window's data must be gone when the browser closes: start
// it again on the same profile and look for the table.
const again = await persistent("firefox", profile, {
  firefoxUserPrefs: { "browser.privatebrowsing.autostart": true },
});
const p2 = again.pages()[0] || (await again.newPage());
await p2.goto(`http://127.0.0.1:${port}/?name=private.db&sw=0`);
await p2.waitForFunction(() => window.ready && db.role.role === "leader");
const after = await p2.evaluate(() => db.sql("SELECT count(*) FROM notes"));
console.log(`after a restart: ${after.text.trim().split("\n")[0]}`);
await again.close();
server.close();
