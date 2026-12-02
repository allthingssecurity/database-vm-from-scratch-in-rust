// Open a page in headless Chromium, Firefox and WebKit (persistent profiles
// on disk, so OPFS is not an in-memory incognito store) and print its result.
// Usage: node run.mjs PAGE [browser...]
import { chromium, firefox, webkit } from "playwright";
const B = { chromium, firefox, webkit };
const page = process.argv[2]; const names = process.argv.slice(3);
for (const n of names.length ? names : Object.keys(B)) {
  const dir = `${process.env.PROFILES || "/tmp/pw"}/${n}-${page}`;
  let ctx;
  try {
    ctx = await B[n].launchPersistentContext(dir, { headless: true });
    const p = ctx.pages()[0] || await ctx.newPage();
    await p.goto(`http://127.0.0.1:8080/${page}`);
    await p.waitForFunction(() => window.result, null, { timeout: 120000 });
    console.log(n, B[n].name(), ctx.browser()?.version() ?? "", JSON.stringify(await p.evaluate(() => window.result)));
  } catch (e) { console.log(n, "FAILED", String(e).split("\n")[0]); }
  await ctx?.close();
}
