// New app versions. The service worker is registered in "prompt" mode: a
// new version installs in the background and waits, and the app shows a
// banner instead of reloading on its own (which could happen mid-review).
//
// An installed PWA resumed from the background never navigates, so the
// browser never looks for a new service worker by itself; we ask it to when
// the app comes back to the foreground and every hour while it stays open.
//
// The banner is driven by the registration itself rather than by Workbox's
// events: it shows only while a new worker is actually waiting behind the
// one controlling this page, and hides as soon as that stops being true.

import { registerSW } from 'virtual:pwa-register';
import { syncNow } from './sync';

const CHECK_EVERY_MS = 60 * 60 * 1000;

type Listener = (available: boolean) => void;
const listeners = new Set<Listener>();
let available = false;
let registration: ServiceWorkerRegistration | undefined;

function setAvailable(value: boolean) {
  if (value === available) return;
  available = value;
  listeners.forEach((l) => l(value));
}

/** True when a new version is installed and waiting to take over this page. */
function refresh() {
  // In development the dev service worker is rebuilt with the server, and
  // Vite reloads the page itself; a banner would only get in the way.
  if (import.meta.env.DEV) return;
  const waiting = registration?.waiting;
  setAvailable(Boolean(waiting && navigator.serviceWorker.controller));
  // If it gets replaced or activated elsewhere (another tab, or DevTools'
  // "Update on reload"), re-evaluate.
  waiting?.addEventListener('statechange', refresh, { once: true });
}

registerSW({
  immediate: true,
  onRegisteredSW(_url, reg) {
    if (!reg) return;
    registration = reg;
    refresh();
    reg.addEventListener('updatefound', () => {
      reg.installing?.addEventListener('statechange', refresh);
    });
    navigator.serviceWorker.addEventListener('controllerchange', refresh);

    const check = () => {
      // Skip while offline or mid-install; errors just mean "try later".
      if (!navigator.onLine || reg.installing) return;
      reg.update().catch(() => {});
    };
    document.addEventListener('visibilitychange', () => {
      if (document.visibilityState === 'visible') check();
    });
    setInterval(check, CHECK_EVERY_MS);
  },
});

export function onUpdateAvailable(l: Listener) {
  listeners.add(l);
  l(available);
  return () => void listeners.delete(l);
}

/** Hides the banner until the next new version (or the next launch). */
export function dismissUpdate() {
  setAvailable(false);
}

/**
 * Activates the waiting version and reloads. Reviews are already stored in
 * IndexedDB the moment they're rated, so nothing is lost; we still try to
 * upload them first, without waiting long if the network is slow.
 */
export async function applyUpdate() {
  let reloading = false;
  const reload = () => {
    if (reloading) return;
    reloading = true;
    location.reload();
  };
  // Reload as soon as the new version takes control.
  navigator.serviceWorker.addEventListener('controllerchange', reload);
  await Promise.race([syncNow(), new Promise((r) => setTimeout(r, 3000))]);
  const waiting = registration?.waiting;
  if (!waiting) return reload();
  waiting.postMessage({ type: 'SKIP_WAITING' });
  // Fallback if no controllerchange arrives (e.g. a page the old worker
  // never controlled).
  setTimeout(reload, 3000);
}
