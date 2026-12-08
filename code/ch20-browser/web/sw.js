// The service worker of the demo page (chapter 20): it keeps a copy of
// the app's files, so the page, its worker and platodb.wasm load with
// the network off. The database is not here: it is in OPFS.
const CACHE = "platodb-ch20-v1";
const FILES = ["./", "./index.html", "./app.js", "./platodb.js", "./worker.js",
  "./idb.js", "./pkg/platodb.wasm", "./signature.sql"];

self.oninstall = (e) => {
  e.waitUntil(caches.open(CACHE).then((c) => c.addAll(FILES)).then(() => self.skipWaiting()));
};
self.onactivate = (e) => e.waitUntil(self.clients.claim());

// The network first, so a rebuilt module is picked up; the copy when
// the network is not there.
self.onfetch = (e) => {
  if (new URL(e.request.url).origin !== location.origin) return;
  e.respondWith(
    fetch(e.request)
      .then((r) => {
        if (r.ok && e.request.method === "GET") {
          const copy = r.clone();
          caches.open(CACHE).then((c) => c.put(e.request, copy));
        }
        return r;
      })
      .catch(() => caches.match(e.request, { ignoreSearch: true })),
  );
};
