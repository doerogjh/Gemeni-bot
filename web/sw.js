// Auto-versioned Service Worker: __BUILD__ and __ASSETS__ are injected at compile time by build.rs
const CACHE_NAME = 'gemeni-pwa-__BUILD__';
const PRECACHE_ASSETS = __ASSETS__;

self.addEventListener('install', (event) => {
  // Кешируем по одному файлу: один отсутствующий ассет больше не ломает
  // установку Service Worker (раньше cache.addAll падал целиком и PWA
  // зацикливалась на «перезапустіть для оновлення»).
  event.waitUntil(
    caches
      .open(CACHE_NAME)
      .then((cache) =>
        Promise.all(
          PRECACHE_ASSETS.map((url) =>
            cache.add(url).catch((err) => {
              console.warn('[sw] пропускаю ассет', url, err);
            })
          )
        )
      )
      .then(() => self.skipWaiting())
  );
});

self.addEventListener('activate', (event) => {
  event.waitUntil(
    caches
      .keys()
      .then((keys) =>
        Promise.all(keys.filter((k) => k !== CACHE_NAME).map((k) => caches.delete(k)))
      )
      .then(() => self.clients.claim())
  );
});

self.addEventListener('fetch', (event) => {
  const url = new URL(event.request.url);
  if (
    event.request.method !== 'GET' ||
    url.origin !== self.location.origin ||
    url.pathname.startsWith('/api/') ||
    url.pathname === '/health'
  ) {
    return;
  }

  // Fonts are immutable: cache-first for instant offline load
  if (url.pathname.startsWith('/fonts/')) {
    event.respondWith(
      caches.match(event.request).then((cached) => cached || fetch(event.request))
    );
    return;
  }

  // App shell & modules: network-first so new deploys appear immediately, offline fallback to cache
  event.respondWith(
    fetch(event.request)
      .then((resp) => {
        if (resp && resp.status === 200) {
          const clone = resp.clone();
          caches.open(CACHE_NAME).then((c) => c.put(event.request, clone));
        }
        return resp;
      })
      .catch(() => caches.match(event.request).then((r) => r || caches.match('/')))
  );
});
