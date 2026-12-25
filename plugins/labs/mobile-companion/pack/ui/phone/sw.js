const KEPT = "lattice-memos-1";
const FILES = ["index.html", "phone.css", "phone.js", "seal.js", "icon.svg", "manifest.json"];
const scope = new URL("./", self.location.href);

self.addEventListener("install", (event) => {
  event.waitUntil(caches.open(KEPT).then((kept) => kept.addAll(FILES)).then(() => self.skipWaiting()));
});

self.addEventListener("activate", (event) => {
  event.waitUntil(self.clients.claim());
});

async function answer(request) {
  const kept = await caches.open(KEPT);
  const known = await kept.match(request, { ignoreSearch: true });
  const fresh = fetch(request).then(async (response) => {
    if (response.ok) await kept.put(request.url.split(/[?#]/)[0], response.clone());
    return response;
  });
  if (!known) return fresh;
  fresh.catch(() => undefined);
  return known;
}

self.addEventListener("fetch", (event) => {
  const { pathname, origin } = new URL(event.request.url);
  const ours = origin === scope.origin && pathname.startsWith(scope.pathname);
  if (ours && event.request.method === "GET") event.respondWith(answer(event.request));
});
