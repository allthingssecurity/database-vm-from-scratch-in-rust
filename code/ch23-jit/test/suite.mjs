// Chapter 23: the conformance suite in each browser with the JIT, every
// program compiled before its first instruction (?jit=always), then
// with it off. Prints each summary and writes each transcript to
// WORK/suite-jit-BROWSER.txt and WORK/suite-off-BROWSER.txt, for run.sh
// to compare with the native build's. Uses chapter 20's Playwright
// (../ch20-browser/node_modules) and its helpers.
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";
import { names, TYPES, version, result }
  from "../../ch20-browser/test/browsers.mjs";

const here = path.dirname(fileURLToPath(import.meta.url));
const roots = {
  "/conformance/": path.resolve(here, "../../platodb/conformance"),
  "/": path.resolve(here, "../web"),
};
const types = { ".html": "text/html", ".js": "text/javascript",
  ".wasm": "application/wasm", ".json": "application/json" };
const list = (dir, pre = "") =>
  fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) => e.isDirectory()
    ? list(path.join(dir, e.name), `${pre}${e.name}/`) : [`${pre}${e.name}`]);
const server = http.createServer((q, r) => {
  const url = decodeURIComponent(q.url.split("?")[0]);
  const prefix = Object.keys(roots).find((p) => url.startsWith(p));
  const root = roots[prefix];
  if (url === "/conformance/index.json") {
    r.writeHead(200, { "Content-Type": "application/json" });
    return r.end(JSON.stringify(list(root).sort()));
  }
  const file = path.join(root, url.slice(prefix.length));
  if (!file.startsWith(root)) { r.writeHead(403); return r.end(); }
  fs.readFile(file, (e, b) => {
    if (e) { r.writeHead(404); return r.end(); }
    r.writeHead(200, { "Content-Type": types[path.extname(file)] ||
      "application/octet-stream", "Cache-Control": "no-store" });
    r.end(b);
  });
});
const port = Number(process.env.PORT || 8023);
await new Promise((ok) => server.listen(port, "127.0.0.1", ok));
const work = path.resolve(process.env.WORK || path.join(here, "../work"));
let failed = 0;
for (const n of names()) {
  console.log(`== ${await version(n)}`);
  for (const mode of ["always", "off"]) {
    const b = await TYPES[n].launch({ headless: true });
    const page = await b.newPage();
    page.on("console", (m) => console.log(`console: ${m.text()}`));
    await page.goto(`http://127.0.0.1:${port}/suite.html?jit=${mode}`);
    const r = await result(page);
    await b.close();
    if (r.error) {
      console.log(`jit=${mode}: error: ${r.error}`);
      failed++;
      continue;
    }
    console.log(`jit=${mode}:`);
    process.stdout.write(r.summary.split("\n").slice(-4).join("\n"));
    const name = mode === "always" ? "jit" : "off";
    fs.writeFileSync(path.join(work, `suite-${name}-${n}.txt`), r.transcript);
    if (!/all pass/.test(r.summary)) failed++;
  }
}
server.close();
process.exit(failed ? 1 : 0);
