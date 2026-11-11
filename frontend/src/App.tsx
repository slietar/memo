import { useEffect, useState } from 'react';
import { api, getToken, setToken, UNAUTHORIZED_EVENT, type Me } from './api';
import { clearAll } from './db';
import { startAutoSync, subscribe, syncNow, type SyncStatus } from './sync';
import { Library } from './components/Library';
import { Login } from './components/Login';
import { Review } from './components/Review';
import { Settings } from './components/Settings';

type Tab = 'review' | 'library' | 'settings';

const ME_KEY = 'memo.me';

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
  const [tab, setTab] = useState<Tab>('review');
  const [status, setStatus] = useState<SyncStatus | null>(null);

  async function signOut(callServer = true) {
    if (callServer) await api.logout().catch(() => {});
    setToken(null);
    localStorage.removeItem(ME_KEY);
    await clearAll();
    setMe(null);
    setSignedIn(false);
  }

  useEffect(() => subscribe(setStatus), []);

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
      })
      .catch(() => {
        /* offline: keep the cached profile */
      });
    void startAutoSync();
  }, [signedIn]);

  if (!signedIn) return <Login onLogin={() => setSignedIn(true)} />;

  return (
    <div className="app">
      <header className="topbar">
        <span className="brand">Memo</span>
        <nav className="tabbar">
          {(['review', 'library', 'settings'] as Tab[]).map((t) => (
            <button key={t} className={tab === t ? 'active' : ''} onClick={() => setTab(t)}>
              {t[0].toUpperCase() + t.slice(1)}
            </button>
          ))}
        </nav>
        {status && (
          <button className="sync-pill" onClick={() => void syncNow()} title="Sync now">
            {status.syncing
              ? 'Syncing…'
              : !status.online
                ? `Offline${status.pending ? ` · ${status.pending} queued` : ''}`
                : status.error
                  ? 'Sync error'
                  : status.pending
                    ? `${status.pending} to upload`
                    : 'Synced'}
          </button>
        )}
      </header>

      <main>
        {tab === 'review' && <Review syncing={status?.syncing ?? false} />}
        {tab === 'library' && <Library />}
        {tab === 'settings' && me && status && (
          <Settings me={me} status={status} onLogout={() => void signOut()} />
        )}
      </main>
    </div>
  );
}
