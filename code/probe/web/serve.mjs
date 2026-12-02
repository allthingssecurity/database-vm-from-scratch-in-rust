// Tiny static server for the OPFS probes (localhost is a secure context).
import http from "node:http"; import fs from "node:fs"; import path from "node:path";
const T = { ".html": "text/html", ".js": "text/javascript", ".mjs": "text/javascript",
  ".wasm": "application/wasm", ".json": "application/json" };
http.createServer((q, r) => {
  const p = path.join(process.cwd(), decodeURIComponent(q.url.split("?")[0]));
  fs.readFile(p, (e, b) => {
    if (e) { r.writeHead(404); return r.end(); }
    r.writeHead(200, { "Content-Type": T[path.extname(p)] || "application/octet-stream" });
    r.end(b);
  });
}).listen(8080, "127.0.0.1");
