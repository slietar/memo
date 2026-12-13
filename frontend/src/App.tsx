import { useEffect, useState } from 'react';
import { api, getToken, setToken, takeAuthRedirect, UNAUTHORIZED_EVENT, type Me } from './api';
import { clearAll } from './db';
import { refreshPush } from './push';
import { applyUpdate, dismissUpdate, onUpdateAvailable } from './update';
import { startAutoSync, subscribe, syncNow, type SyncStatus } from './sync';
import { Library } from './components/Library';
import { Login } from './components/Login';
import { Review } from './components/Review';
import { Settings } from './components/Settings';
import { Stats } from './components/Stats';

type Tab = 'review' | 'library' | 'stats' | 'settings';

const ME_KEY = 'memo.me';

// Back from GitHub: keep the token, or the reason it failed. Outside the
// component so it runs once, before the first render.
const authError = takeAuthRedirect();
const TABS: Tab[] = ['review', 'library', 'stats', 'settings'];

/** `?tab=review` (from a notification) picks the tab once, then is dropped. */
function initialTab(): Tab {
  const params = new URLSearchParams(location.search);
  const tab = params.get('tab') as Tab | null;
  if (tab) {
    params.delete('tab');
    const qs = params.toString();
    history.replaceState(null, '', location.pathname + (qs ? `?${qs}` : '') + location.hash);
  }
  return tab && TABS.includes(tab) ? tab : 'review';
}

function cachedMe(): Me | null {
  try {
    return JSON.parse(localStorage.getItem(ME_KEY) ?? 'null');
  } catch {
    return null;
  }
}

export default function App() {
  const [signedIn, setSignedIn] = useState(() => getToken() !== null);
  const [me, setMe] = useState<Me | null>(cachedMe);
  const [tab, setTab] = useState<Tab>(initialTab);
  const [status, setStatus] = useState<SyncStatus | null>(null);
  const [updateAvailable, setUpdateAvailable] = useState(false);
  const [updating, setUpdating] = useState(false);

  async function signOut(callServer = true) {
    if (callServer) await api.logout().catch(() => {});
    setToken(null);
    localStorage.removeItem(ME_KEY);
    await clearAll();
    setMe(null);
    setSignedIn(false);
  }

  useEffect(() => subscribe(setStatus), []);
  useEffect(() => onUpdateAvailable(setUpdateAvailable), []);

  // Tapping a notification while Memo is open: the service worker asks us
  // to switch tabs instead of opening a second window.
  useEffect(() => {
    if (!('serviceWorker' in navigator)) return;
    const onMessage = (e: MessageEvent) => {
      if (e.data?.type === 'memo:open' && TABS.includes(e.data.tab)) setTab(e.data.tab);
    };
    navigator.serviceWorker.addEventListener('message', onMessage);
    return () => navigator.serviceWorker.removeEventListener('message', onMessage);
  }, []);

  useEffect(() => {
    const onUnauthorized = () => void signOut(false);
    window.addEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
    return () => window.removeEventListener(UNAUTHORIZED_EVENT, onUnauthorized);
  }, []);

  useEffect(() => {
    if (!signedIn) return;
    api
      .me()
      .then((m) => {
        setMe(m);
        localStorage.setItem(ME_KEY, JSON.stringify(m));
        void refreshPush(m.timezone).catch(() => {});
      })
      .catch(() => {
        /* offline: keep the cached profile */
      });
    void startAutoSync();
  }, [signedIn]);

  if (!signedIn) return <Login error={authError} />;

  return (
    <div className="app">
      <header className="topbar">
        <span className="brand">Memo</span>
        <nav className="tabbar">
          {TABS.map((t) => (
            <button key={t} className={tab === t ? 'active' : ''} onClick={() => setTab(t)}>
              {t[0].toUpperCase() + t.slice(1)}
            </button>
          ))}
        </nav>
        {status && (
          <button className="sync-pill" onClick={() => void syncNow()} title="Upload reviews now">
            {status.syncing
              ? 'Saving reviews…'
              : !status.online
                ? `Offline${status.pending ? ` · ${status.pending} to upload` : ''}`
                : status.error
                  ? 'Upload failed'
                  : status.pending
                    ? `${status.pending} to upload`
                    : 'Reviews saved'}
          </button>
        )}
      </header>

      {updateAvailable && (
        <div className="update-banner" role="status">
          <span>A new version of Memo is available.</span>
          <button
            className="primary"
            disabled={updating}
            onClick={() => {
              setUpdating(true);
              void applyUpdate();
            }}
          >
            {updating ? 'Updating…' : 'Reload'}
          </button>
          {!updating && (
            <button className="link" onClick={dismissUpdate}>
              Later
            </button>
          )}
        </div>
      )}

      <main>
        {tab === 'review' && <Review syncing={status?.syncing ?? false} />}
        {tab === 'library' && <Library />}
        {tab === 'stats' && <Stats />}
        {tab === 'settings' && me && status && (
          <Settings
            me={me}
            status={status}
            onMeChange={(m) => {
              setMe(m);
              localStorage.setItem(ME_KEY, JSON.stringify(m));
            }}
            onLogout={() => void signOut()}
          />
        )}
      </main>
    </div>
  );
}
