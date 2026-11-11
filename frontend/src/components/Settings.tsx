import { useEffect, useState } from 'react';
import { api, type Me, type Repo } from '../api';
import { syncNow, type SyncStatus } from '../sync';

export function Settings({
  me,
  status,
  onLogout,
}: {
  me: Me;
  status: SyncStatus;
  onLogout: () => void;
}) {
  const [repo, setRepo] = useState<Repo | null>(null);
  const [url, setUrl] = useState('');
  const [branch, setBranch] = useState('');
  const [token, setToken] = useState('');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  const [newPerDay, setNewPerDay] = useState(me.new_per_day);
  const [retention, setRetention] = useState(me.desired_retention);

  useEffect(() => {
    api
      .repo()
      .then((r) => {
        setRepo(r);
        setUrl(r?.url ?? '');
        setBranch(r?.branch ?? '');
      })
      .catch(() => setMessage('Settings need a connection.'));
  }, []);

  async function saveAndSync(e: React.FormEvent) {
    e.preventDefault();
    setBusy(true);
    setMessage(null);
    try {
      await api.putRepo({
        url,
        branch: branch || null,
        // Only send the token when the user typed one.
        ...(token ? { access_token: token } : {}),
      });
      setToken('');
      const report = await api.syncRepo();
      setMessage(
        `Imported ${report.imported} entries from ${report.commit.slice(0, 7)}` +
          (report.warnings.length ? `, ${report.warnings.length} skipped.` : '.'),
      );
      await syncNow();
    } catch (err) {
      setMessage((err as Error).message);
    } finally {
      setRepo(await api.repo().catch(() => null));
      setBusy(false);
    }
  }

  async function removeToken() {
    if (!repo) return;
    setRepo(await api.putRepo({ url: repo.url, branch: repo.branch, access_token: null }));
  }

  async function saveScheduling() {
    await api.updateMe({ new_per_day: newPerDay, desired_retention: retention });
    setMessage('Saved.');
    await syncNow();
  }

  return (
    <div className="settings">
      <section>
        <h2>Content repository</h2>
        <p className="muted small">
          Memo reads Markdown entries from this Git repo. It never writes to it. For a private repo,
          paste a read-only access token (on GitHub: a fine-grained token with “Contents: read” on
          this repo only).
        </p>
        <form onSubmit={saveAndSync}>
          <label>
            HTTPS URL
            <input
              required
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              placeholder="https://github.com/you/notes.git"
              autoCapitalize="off"
              autoCorrect="off"
            />
          </label>
          <label>
            Branch <span className="muted">(blank for the default branch)</span>
            <input value={branch} onChange={(e) => setBranch(e.target.value)} placeholder="main" />
          </label>
          <label>
            Access token{' '}
            {repo?.has_token && (
              <span className="muted">
                (saved —{' '}
                <button type="button" className="link" onClick={() => void removeToken()}>
                  remove
                </button>
                )
              </span>
            )}
            <input
              type="password"
              value={token}
              onChange={(e) => setToken(e.target.value)}
              placeholder={repo?.has_token ? 'Leave blank to keep' : 'Only for private repos'}
              autoComplete="off"
            />
          </label>
          <button className="primary" disabled={busy || !status.online}>
            {busy ? 'Syncing…' : 'Save and sync'}
          </button>
        </form>
        {message && <p className="message">{message}</p>}
        {repo && (
          <div className="muted small">
            {repo.last_synced_at && (
              <p>Last synced {new Date(repo.last_synced_at).toLocaleString()}</p>
            )}
            {repo.last_error && <p className="error">Last error: {repo.last_error}</p>}
            {repo.warnings.length > 0 && (
              <details>
                <summary>{repo.warnings.length} file(s) skipped</summary>
                <ul>
                  {repo.warnings.map((w) => (
                    <li key={w.path}>
                      <code>{w.path}</code>: {w.reason}
                    </li>
                  ))}
                </ul>
              </details>
            )}
          </div>
        )}
      </section>

      <section>
        <h2>Scheduling</h2>
        <label>
          New entries per day
          <input
            type="number"
            min={0}
            max={1000}
            value={newPerDay}
            onChange={(e) => setNewPerDay(Number(e.target.value))}
          />
        </label>
        <label>
          Target retention: {Math.round(retention * 100)}%
          <input
            type="range"
            min={0.7}
            max={0.99}
            step={0.01}
            value={retention}
            onChange={(e) => setRetention(Number(e.target.value))}
          />
        </label>
        <button onClick={() => void saveScheduling()} disabled={!status.online}>
          Save
        </button>
      </section>

      <section>
        <h2>Account</h2>
        <p className="muted small">
          Signed in as <strong>{me.username}</strong>.{' '}
          {status.pending > 0 && `${status.pending} review(s) not yet uploaded.`}
        </p>
        <button onClick={onLogout}>Sign out</button>
      </section>
    </div>
  );
}
