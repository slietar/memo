// Offline store. The server is the source of truth for schedules; this keeps
// enough to review without a connection:
//   queue  - cards due now or within the next day, as last fetched
//   outbox - reviews made locally that the server hasn't acknowledged yet
//   meta   - small key/value facts (last successful sync, ...)

import { openDB, type DBSchema, type IDBPDatabase } from 'idb';
import type { QueueItem, ReviewIn } from './api';

export interface LocalItem extends QueueItem {
  /** When this item should be shown, by the device clock (ISO). */
  localDue: string;
  /** Position from the server, to keep new cards in file order. */
  order: number;
  /** Random sort key for cards under review, kept across syncs so the order
   * doesn't jump around mid-session. */
  shuffle: number;
  /** Set when the card was rated "Again": it goes to the end of the tab it
   * was in (by this time, oldest first) instead of waiting out the server's
   * relearning delay. Kept across syncs until the card is rated otherwise. */
  requeuedAt?: string;
  /** The tab the card was requeued from, so a new card stays on "New" even
   * once the server has given it a schedule. */
  requeuedFrom?: 'new' | 'due';
}

/** Whether the card belongs on the "New" tab. */
export function isNew(it: LocalItem) {
  return it.requeuedFrom ? it.requeuedFrom === 'new' : it.state === null;
}

interface MemoDB extends DBSchema {
  queue: { key: string; value: LocalItem; indexes: { localDue: string } };
  outbox: { key: string; value: ReviewIn };
  meta: { key: string; value: unknown };
}

let dbPromise: Promise<IDBPDatabase<MemoDB>> | null = null;

function db() {
  dbPromise ??= openDB<MemoDB>('memo', 1, {
    upgrade(d) {
      const queue = d.createObjectStore('queue', { keyPath: 'entry.id' });
      queue.createIndex('localDue', 'localDue');
      d.createObjectStore('outbox', { keyPath: 'id' });
      d.createObjectStore('meta');
    },
  });
  return dbPromise;
}

export async function replaceQueue(items: QueueItem[]) {
  const d = await db();
  const tx = d.transaction(['queue', 'outbox'], 'readwrite');
  // Anything still in the outbox was reviewed after the server built this
  // queue; don't show it again.
  const pending = new Set((await tx.objectStore('outbox').getAll()).map((r) => r.entry_id));
  const queue = tx.objectStore('queue');
  const old = new Map((await queue.getAll()).map((it) => [it.entry.id, it]));
  await queue.clear();
  const now = new Date().toISOString();
  const fresh = items.filter((it) => !pending.has(it.entry.id));
  const kept = new Set(fresh.map((it) => it.entry.id));
  await Promise.all([
    ...fresh.map((it, order) => {
      const prev = old.get(it.entry.id);
      const requeue = prev?.requeuedAt
        ? { requeuedAt: prev.requeuedAt, requeuedFrom: prev.requeuedFrom }
        : {};
      return queue.put({
        ...it,
        // A requeued card stays available now rather than at the server's
        // relearning time.
        localDue: prev?.requeuedAt ? prev.localDue : (it.state?.due ?? now),
        order,
        shuffle: prev?.shuffle ?? Math.random(),
        ...requeue,
      });
    }),
    // A requeued card whose "Again" hasn't reached the server yet: keep the
    // local copy so it doesn't drop out of the session.
    ...[...old.values()]
      .filter((it) => it.requeuedAt && pending.has(it.entry.id) && !kept.has(it.entry.id))
      .map((it) => queue.put(it)),
  ]);
  await tx.done;
}

/** Items due by the device clock: cards under review in random order, then
 * new cards in file order, then requeued cards in the order they were
 * requeued. */
export async function dueItems(now = new Date()): Promise<LocalItem[]> {
  const d = await db();
  const items = await d.getAllFromIndex(
    'queue',
    'localDue',
    IDBKeyRange.upperBound(now.toISOString()),
  );
  return items.sort((a, b) => {
    if (!!a.requeuedAt !== !!b.requeuedAt) return a.requeuedAt ? 1 : -1;
    if (a.requeuedAt && b.requeuedAt) return a.requeuedAt.localeCompare(b.requeuedAt);
    const aNew = a.state === null ? 1 : 0;
    const bNew = b.state === null ? 1 : 0;
    if (aNew !== bNew) return aNew - bNew;
    return aNew ? a.order - b.order : (a.shuffle ?? 0) - (b.shuffle ?? 0);
  });
}

export async function queueSize() {
  return (await db()).count('queue');
}

/** Record a review locally: queue it for upload and update the local queue. */
export async function recordReview(item: LocalItem, review: ReviewIn) {
  const d = await db();
  const tx = d.transaction(['queue', 'outbox'], 'readwrite');
  await tx.objectStore('outbox').put(review);
  if (review.rating === 1) {
    // "Again": move it to the end of the tab it was on. The review still goes
    // to the server, which records the lapse. Previews are stale now.
    await tx.objectStore('queue').put({
      ...item,
      localDue: review.reviewed_at,
      previews: null,
      requeuedAt: review.reviewed_at,
      requeuedFrom: isNew(item) ? 'new' : 'due',
    });
  } else {
    await tx.objectStore('queue').delete(item.entry.id);
  }
  await tx.done;
}

export async function pendingReviews(): Promise<ReviewIn[]> {
  return (await db()).getAll('outbox');
}

export async function clearReviews(ids: string[]) {
  const d = await db();
  const tx = d.transaction('outbox', 'readwrite');
  await Promise.all(ids.map((id) => tx.store.delete(id)));
  await tx.done;
}

export async function getMeta<T>(key: string): Promise<T | undefined> {
  return (await db()).get('meta', key) as Promise<T | undefined>;
}

export async function setMeta(key: string, value: unknown) {
  await (await db()).put('meta', value, key);
}

export async function clearAll() {
  const d = await db();
  const tx = d.transaction(['queue', 'outbox', 'meta'], 'readwrite');
  await Promise.all([
    tx.objectStore('queue').clear(),
    tx.objectStore('outbox').clear(),
    tx.objectStore('meta').clear(),
  ]);
  await tx.done;
}
