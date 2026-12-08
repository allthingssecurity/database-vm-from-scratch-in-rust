// Playwright's three browsers, headless, for chapter 20's tests.
import { chromium, firefox, webkit } from "playwright";

export const TYPES = { chromium, firefox, webkit };

// The browsers to test: BROWSERS="chromium firefox" or all three.
export function names() {
  const env = process.env.BROWSERS;
  return env ? env.split(/[ ,]+/).filter(Boolean) : Object.keys(TYPES);
}

// "chromium 159.0.8154.6": the browser build a test ran on.
export async function version(name) {
  const b = await TYPES[name].launch({ headless: true });
  const v = `${name} ${b.version()}`;
  await b.close();
  return v;
}

// A browser with a profile on disk (dir), so OPFS and IndexedDB survive
// a restart, as they do for a user. extra: more launch options.
export function persistent(name, dir, extra = {}) {
  return TYPES[name].launchPersistentContext(dir, { headless: true, ...extra });
}

// Waits for window.result on a page and returns it.
export async function result(page, timeout = 300000) {
  await page.waitForFunction(() => window.result !== undefined, null, { timeout });
  return page.evaluate(() => window.result);
}

// Removes databases from the origin's OPFS and IndexedDB, in a page of
// its own (web/clean.html), so that a test starts from nothing.
export async function clean(ctx, port, names) {
  const p = await ctx.newPage();
  await p.goto(`http://127.0.0.1:${port}/clean.html?names=${names.join(",")}`);
  const gone = await result(p, 30000);
  await p.close();
  return gone;
}
