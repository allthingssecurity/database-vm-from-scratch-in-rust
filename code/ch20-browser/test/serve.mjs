// A static server for chapter 20 on 127.0.0.1 (a page from localhost is a
// secure context, which OPFS, Web Locks and service workers require). No
// special headers: platodb needs neither SharedArrayBuffer nor COOP/COEP.
//   /                the demo page and the worker (web/)
//   /conformance/    the suite (code/platodb/conformance), and
//                    /conformance/index.json, the list of its files
//   /work/           the files run.sh makes (WORK, default work/)
// Usage: node test/serve.mjs [PORT]    (default 8020)
import http from "node:http";
import fs from "node:fs";
import path from "node:path";
import { fileURLToPath } from "node:url";

const here = path.dirname(fileURLToPath(import.meta.url));
const roots = {
  "/conformance/": path.resolve(here, "../../platodb/conformance"),
  "/work/": path.resolve(process.env.WORK || path.join(here, "../work")),
  "/": path.resolve(here, "../web"),
};
const types = {
  ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript",
  ".wasm": "application/wasm", ".json": "application/json",
  ".css": "text/css",
};

// Every file under dir, as paths with "/".
function list(dir, pre = "") {
  return fs.readdirSync(dir, { withFileTypes: true }).flatMap((e) =>
    e.isDirectory() ? list(path.join(dir, e.name), `${pre}${e.name}/`) : [`${pre}${e.name}`]);
}

export function serve(port = 8020) {
  const server = http.createServer((q, r) => {
    const url = decodeURIComponent(q.url.split("?")[0]);
    const prefix = Object.keys(roots).find((p) => url.startsWith(p));
    const root = roots[prefix];
    if (url === "/conformance/index.json") {
      r.writeHead(200, { "Content-Type": "application/json" });
      return r.end(JSON.stringify(list(root).sort()));
    }
    let file = path.join(root, url.slice(prefix.length));
    if (!file.startsWith(root)) { r.writeHead(403); return r.end(); }
    if (url.endsWith("/")) file = path.join(file, "index.html");
    fs.readFile(file, (e, b) => {
      if (e) { r.writeHead(404); return r.end(); }
      r.writeHead(200, {
        "Content-Type": types[path.extname(file)] || "application/octet-stream",
        "Cache-Control": "no-store",
      });
      r.end(b);
    });
  });
  return new Promise((ok) => server.listen(port, "127.0.0.1", () => ok(server)));
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  const port = Number(process.argv[2] || 8020);
  await serve(port);
  console.log(`http://127.0.0.1:${port}/`);
}
