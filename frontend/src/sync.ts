// Moves reviews up and the queue down whenever we're online.

import { api, ApiError } from './api';
import * as store from './db';

export interface SyncStatus {
  online: boolean;
  syncing: boolean;
  pending: number;
  lastSync: string | null;
  error: string | null;
}

type Listener = (s: SyncStatus) => void;

let status: SyncStatus = {
  online: navigator.onLine,
  syncing: false,
  pending: 0,
  lastSync: null,
  error: null,
};
const listeners = new Set<Listener>();

function update(patch: Partial<SyncStatus>) {
  status = { ...status, ...patch };
  listeners.forEach((l) => l(status));
}

export function subscribe(l: Listener) {
  listeners.add(l);
  l(status);
  return () => void listeners.delete(l);
}

function startOfLocalDay() {
  const d = new Date();
  d.setHours(0, 0, 0, 0);
  return d;
}

let running: Promise<void> | null = null;

/** Upload pending reviews, then refresh the local queue. Safe to call often. */
export function syncNow(): Promise<void> {
  running ??= (async () => {
    update({ syncing: true, error: null });
    try {
      const pending = await store.pendingReviews();
      if (pending.length > 0) {
        const result = await api.syncReviews(pending);
        // Applied, duplicate and rejected reviews are all done with: a
        // rejected one would be rejected again forever.
        await store.clearReviews([
          ...result.applied.map((r) => r.id),
          ...result.duplicates,
          ...result.rejected.map((r) => r.id),
        ]);
        if (result.rejected.length) console.warn('reviews rejected', result.rejected);
      }
      const queue = await api.queue(startOfLocalDay());
      await store.replaceQueue(queue.items);
      const lastSync = new Date().toISOString();
      await store.setMeta('lastSync', lastSync);
      update({ lastSync, online: true });
    } catch (e) {
      const offline = !(e instanceof ApiError);
      update({
        error: offline ? null : (e as Error).message,
        online: !offline && navigator.onLine,
      });
    } finally {
      update({ syncing: false, pending: (await store.pendingReviews()).length });
      running = null;
    }
  })();
  return running;
}

export async function refreshPending() {
  update({ pending: (await store.pendingReviews()).length });
}

/** Wire up automatic syncing. Call once at startup. */
let started = false;

export async function startAutoSync() {
  if (started) return syncNow();
  started = true;
  update({ lastSync: (await store.getMeta<string>('lastSync')) ?? null });
  await refreshPending();

  window.addEventListener('online', () => {
    update({ online: true });
    void syncNow();
  });
  window.addEventListener('offline', () => update({ online: false }));
  document.addEventListener('visibilitychange', () => {
    if (document.visibilityState === 'visible') void syncNow();
  });
  // Push reviews reasonably promptly while the app is open.
  setInterval(() => {
    if (navigator.onLine && status.pending > 0) void syncNow();
  }, 60_000);

  void syncNow();
}
