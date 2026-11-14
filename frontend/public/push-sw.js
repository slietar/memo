// Push handlers, loaded into the generated Workbox service worker through
// `workbox.importScripts` in vite.config.ts. The server sends JSON:
// {title, body, url, tag} (see backend/src/push.rs).

self.addEventListener('push', (event) => {
  let data = {};
  try {
    data = event.data ? event.data.json() : {};
  } catch {
    data = { body: event.data ? event.data.text() : '' };
  }
  // Every push must show a notification: iOS revokes the subscription of
  // apps that receive pushes silently.
  event.waitUntil(
    self.registration
      .showNotification(data.title || 'Memo', {
        body: data.body || 'Cards are waiting for you.',
        tag: data.tag || 'memo',
        // Alert again when replacing an earlier notification with the same
        // tag; otherwise a second "Send a test" updates it silently.
        renotify: true,
        icon: '/pwa-192.png',
        badge: '/pwa-192.png',
        data: { url: data.url || '/?tab=review' },
      })
      .then(() => console.log('[memo] notification shown:', data.body))
      .catch((e) => {
        console.error('[memo] showNotification failed:', e);
        throw e;
      }),
  );
});

self.addEventListener('notificationclick', (event) => {
  event.notification.close();
  const url = new URL(event.notification.data?.url || '/?tab=review', self.location.origin);
  event.waitUntil(
    (async () => {
      const windows = await self.clients.matchAll({ type: 'window', includeUncontrolled: true });
      const open = windows.find((c) => new URL(c.url).origin === url.origin);
      if (open) {
        // The app switches tabs itself, without reloading (see App.tsx).
        open.postMessage({ type: 'memo:open', tab: url.searchParams.get('tab') || 'review' });
        return open.focus();
      }
      return self.clients.openWindow(url.href);
    })(),
  );
});

// One-time migration. Versions before the update banner activated new
// service workers immediately; from then on they wait for the user to tap
// Reload. The first waiting-mode worker installed over an old one would
// wait behind it forever (the old app has no banner), so that one worker
// takes over immediately. Later ones find the marker and wait as intended.
const PROMPT_MODE_MARKER = '/__memo/prompt-mode';
self.addEventListener('install', (event) => {
  event.waitUntil(
    (async () => {
      const cache = await caches.open('memo-meta');
      if (await cache.match(PROMPT_MODE_MARKER)) return;
      await cache.put(PROMPT_MODE_MARKER, new Response('1'));
      await self.skipWaiting();
    })(),
  );
});
