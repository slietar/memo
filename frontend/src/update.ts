// New app versions. The service worker is registered in "prompt" mode: a
// new version installs in the background and waits, and the app shows a
// banner instead of reloading on its own (which could happen mid-review).
//
// An installed PWA resumed from the background never navigates, so the
// browser never looks for a new service worker by itself; we ask it to when
// the app comes back to the foreground and every hour while it stays open.

import { registerSW } from 'virtual:pwa-register';
import { syncNow } from './sync';

const CHECK_EVERY_MS = 60 * 60 * 1000;

type Listener = (available: boolean) => void;
const listeners = new Set<Listener>();
let available = false;

const updateSW = registerSW({
  immediate: true,
  onNeedRefresh() {
    available = true;
    listeners.forEach((l) => l(true));
  },
  onRegisteredSW(_url, registration) {
    if (!registration) return;
    const check = () => {
      // Skip while offline or mid-install; errors just mean "try later".
      if (!navigator.onLine || registration.installing) return;
      registration.update().catch(() => {});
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
  // Reload as soon as the new version takes control. A page the old worker
  // never controlled (e.g. the very first visit) gets no such event, so
  // reload anyway after a moment.
  navigator.serviceWorker.addEventListener('controllerchange', reload);
  await Promise.race([syncNow(), new Promise((r) => setTimeout(r, 3000))]);
  setTimeout(reload, 2000);
  await updateSW(false);
}
