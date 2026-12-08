// The conformance suite in each browser: suite.html runs it in a
// dedicated worker on wasm32-unknown-unknown. Prints the summary and
// writes the transcript to WORK/suite-BROWSER.txt, to be compared with
// the native build's.
import fs from "node:fs";
import path from "node:path";
import { serve } from "./serve.mjs";
import { names, TYPES, version, result } from "./browsers.mjs";

const work = path.resolve(process.env.WORK || "work");
const port = Number(process.env.PORT || 8020);
const server = await serve(port);
let failed = 0;
for (const n of names()) {
  console.log(`== ${await version(n)}`);
  const b = await TYPES[n].launch({ headless: true });
  const page = await b.newPage();
  page.on("console", (m) => console.log(`console: ${m.text()}`));
  await page.goto(`http://127.0.0.1:${port}/suite.html`);
  const r = await result(page);
  await b.close();
  if (r.error) {
    console.log(`error: ${r.error}`);
    failed++;
    continue;
  }
  process.stdout.write(r.summary.split("\n").slice(-3).join("\n"));
  fs.writeFileSync(path.join(work, `suite-${n}.txt`), r.transcript);
  if (!/all pass/.test(r.summary)) failed++;
}
server.close();
process.exit(failed ? 1 : 0);
