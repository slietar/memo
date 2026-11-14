// Web Push on this device: permission, subscription, and handing the
// subscription to the server. The server decides when to notify (see
// backend/src/push.rs); the service worker shows it (public/push-sw.js).

import { api } from './api';

export type PushSupport =
  | 'supported'
  /** iOS/iPadOS Safari: push only works once Memo is added to the Home Screen (16.4+). */
  | 'needs-install'
  | 'unsupported';

const isIos = () =>
  /iPad|iPhone|iPod/.test(navigator.userAgent) ||
  // iPadOS reports itself as a Mac.
  (navigator.platform === 'MacIntel' && navigator.maxTouchPoints > 1);

const isStandalone = () =>
  window.matchMedia('(display-mode: standalone)').matches ||
  (navigator as { standalone?: boolean }).standalone === true;

export function pushSupport(): PushSupport {
  const ok = 'serviceWorker' in navigator && 'PushManager' in window && 'Notification' in window;
  if (ok) return 'supported';
  if (isIos() && !isStandalone()) return 'needs-install';
  return 'unsupported';
}

export const timeZone = () => Intl.DateTimeFormat().resolvedOptions().timeZone;

function decodeKey(base64url: string): Uint8Array<ArrayBuffer> {
  const b64 = base64url.replace(/-/g, '+').replace(/_/g, '/');
  const raw = atob(b64 + '='.repeat((4 - (b64.length % 4)) % 4));
  return Uint8Array.from(raw, (c) => c.charCodeAt(0));
}

const sameBytes = (a: Uint8Array, b: Uint8Array) =>
  a.length === b.length && a.every((x, i) => x === b[i]);

export async function currentSubscription(): Promise<PushSubscription | null> {
  if (pushSupport() !== 'supported') return null;
  const reg = await navigator.serviceWorker.getRegistration();
  return (await reg?.pushManager.getSubscription()) ?? null;
}

/**
 * Asks for permission (must run from a tap on iOS), subscribes and registers
 * the subscription with the server. Throws with a readable message.
 */
export async function enablePush(): Promise<void> {
  if (pushSupport() !== 'supported') throw new Error('This browser cannot receive notifications.');
  const permission = await Notification.requestPermission();
  if (permission !== 'granted') {
    throw new Error(
      permission === 'denied'
        ? 'Notifications are blocked for Memo. Allow them in the system or browser settings.'
        : 'Notifications were not allowed.',
    );
  }
  const reg = await navigator.serviceWorker.ready;
  const { public_key } = await api.pushKey();
  let sub = await reg.pushManager.getSubscription();
  // A subscription made with another server key can't be reused.
  const key = decodeKey(public_key);
  const current = sub?.options.applicationServerKey;
  if (sub && current && !sameBytes(new Uint8Array(current), key)) {
    await sub.unsubscribe();
    sub = null;
  }
  sub ??= await reg.pushManager.subscribe({
    userVisibleOnly: true,
    applicationServerKey: key,
  });
  await api.pushSubscribe(sub.toJSON());
  await api.updateMe({ notify_enabled: true, timezone: timeZone() });
}

export async function disablePush(): Promise<void> {
  const sub = await currentSubscription();
  if (!sub) return;
  await api.pushUnsubscribe(sub.endpoint).catch(() => {
    /* offline: the server drops it at the next failed send */
  });
  await sub.unsubscribe();
}

/**
 * Keeps the server's copy fresh: browsers may rotate subscriptions, and the
 * time zone changes when travelling. Called on app start.
 */
export async function refreshPush(currentTz: string | undefined): Promise<void> {
  const sub = await currentSubscription();
  if (!sub || Notification.permission !== 'granted') return;
  await api.pushSubscribe(sub.toJSON());
  if (currentTz !== timeZone()) await api.updateMe({ timezone: timeZone() });
}
