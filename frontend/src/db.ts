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
  const shuffles = new Map((await queue.getAll()).map((it) => [it.entry.id, it.shuffle]));
  await queue.clear();
  const now = new Date().toISOString();
  await Promise.all(
    items
      .filter((it) => !pending.has(it.entry.id))
      .map((it, order) =>
        queue.put({
          ...it,
          localDue: it.state?.due ?? now,
          order,
          shuffle: shuffles.get(it.entry.id) ?? Math.random(),
        }),
      ),
  );
  await tx.done;
}

/** Items due by the device clock: cards under review in random order, then
 * new cards in file order. */
export async function dueItems(now = new Date()): Promise<LocalItem[]> {
  const d = await db();
  const items = await d.getAllFromIndex(
    'queue',
    'localDue',
    IDBKeyRange.upperBound(now.toISOString()),
  );
  return items.sort((a, b) => {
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
export async function recordReview(item: LocalItem, review: ReviewIn, relearnAt: Date | null) {
  const d = await db();
  const tx = d.transaction(['queue', 'outbox'], 'readwrite');
  await tx.objectStore('outbox').put(review);
  if (relearnAt) {
    // "Again": bring it back later in this session. Previews are stale now.
    await tx
      .objectStore('queue')
      .put({ ...item, localDue: relearnAt.toISOString(), previews: null });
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
