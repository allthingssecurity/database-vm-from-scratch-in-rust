// The social app offline (chapter 20). With a fresh profile: open the
// demo page (its service worker keeps copies of the page, the worker and
// platodb.wasm), load social.db into OPFS, ask chapter 18's signature
// query; then turn the network off (Playwright's offline mode, and the
// server stopped as well: Firefox's offline mode let a request to
// 127.0.0.1 through), reload, and ask again.
import fs from "node:fs";
import path from "node:path";
import { serve } from "./serve.mjs";
import { clean, names, persistent, version } from "./browsers.mjs";

const here = path.dirname(new URL(import.meta.url).pathname);
const work = path.resolve(process.env.WORK || path.join(here, "../work"));
const port = Number(process.env.PORT || 8020);
let server = await serve(port);
let bad = 0;

const ready = (p) => p.waitForFunction(
  () => window.ready && db.role.role === "leader", null, { timeout: 30000 });

for (const n of names()) {
  console.log(`== ${await version(n)}`);
  const profile = path.join(work, "profiles", `${n}-offline`);
  fs.rmSync(profile, { recursive: true, force: true });
  const ctx = await persistent(n, profile);
  await clean(ctx, port, ["social.db"]);
  const page = ctx.pages()[0] || (await ctx.newPage());
  await page.goto(`http://127.0.0.1:${port}/`);
  await ready(page);
  // Wait until the service worker controls the page.
  await page.evaluate(() => navigator.serviceWorker.ready);
  await page.reload();
  await ready(page);
  const controlled = await page.evaluate(() => !!navigator.serviceWorker.controller);
  console.log(`service worker controls the page: ${controlled}`);
  // Firefox asks the user; headless, nobody answers. Wait 5 s at most.
  await page.waitForFunction(() => window.persisted !== "not answered yet",
    null, { timeout: 5000 }).catch(() => {});
  const persisted = await page.evaluate(() => window.persisted);
  console.log(`navigator.storage.persist(): ${persisted}`);
  await page.click("#load");
  await page.waitForFunction(() => /opened social.db/.test(document.getElementById("out").textContent));
  await page.click("#signature");
  await page.waitForFunction(() => /rows, 0 changes/.test(document.getElementById("out").textContent));
  const online = await page.textContent("#out");
  await ctx.setOffline(true);
  server.closeAllConnections();
  await new Promise((ok) => server.close(ok));
  await page.reload();
  await ready(page);
  const probe = await page.evaluate(() =>
    fetch("/conformance/index.json").then(() => "reached", (e) => `failed (${e.name})`));
  console.log(`offline: a request the cache cannot answer ${probe}`);
  console.log(`offline: ${await page.textContent("#status")}`);
  await page.evaluate(() => (document.getElementById("out").textContent = ""));
  await page.click("#signature");
  await page.waitForFunction(() => /rows, 0 changes/.test(document.getElementById("out").textContent));
  const offline = await page.textContent("#out");
  console.log(offline.trim());
  console.log(`the same answer as online: ${offline === online}`);
  if (offline !== online || !controlled) bad++;
  await ctx.close();
  server = await serve(port);
}
server.close();
process.exit(bad ? 1 : 0);
