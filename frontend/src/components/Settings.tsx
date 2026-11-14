import { useEffect, useState } from 'react';
import { api, type Me, type Repo } from '../api';
import { syncNow, type SyncStatus } from '../sync';
import { Notifications } from './Notifications';

/** `git@host:path` or `ssh://...` */
function isSshUrl(url: string) {
  const u = url.trim();
  return u.startsWith('ssh://') || /^[\w.-]+@[\w.-]+:/.test(u);
}

export function Settings({
  me,
  status,
  onMeChange,
  onLogout,
}: {
  me: Me;
  status: SyncStatus;
  /** Saved settings, so the page doesn't reopen with the values it had at sign-in. */
  onMeChange: (me: Me) => void;
  onLogout: () => void;
}) {
  const [repo, setRepo] = useState<Repo | null>(null);
  const [url, setUrl] = useState('');
  const [branch, setBranch] = useState('');
  const [token, setToken] = useState('');
  const [sshKey, setSshKey] = useState('');
  const [pasting, setPasting] = useState(false);
  const [copied, setCopied] = useState(false);
  const isSsh = isSshUrl(url);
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
        // Only send secrets the user typed; blank keeps what's saved.
        ...(token && !isSsh ? { access_token: token } : {}),
        ...(sshKey && isSsh ? { ssh_private_key: sshKey } : {}),
      });
      setToken('');
      setSshKey('');
      setPasting(false);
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

  async function generateKey() {
    setBusy(true);
    setMessage(null);
    try {
      // The key belongs to the repo row, so save the URL first.
      await api.putRepo({ url, branch: branch || null });
      setRepo(await api.generateSshKey());
      setPasting(false);
      setMessage('Key generated. Add it to the repo on GitHub, then press Save and fetch.');
    } catch (err) {
      setMessage((err as Error).message);
    } finally {
      setBusy(false);
    }
  }

  async function removeKey() {
    if (!repo) return;
    setRepo(await api.putRepo({ url: repo.url, branch: repo.branch, ssh_private_key: null }));
  }

  async function copyPublicKey() {
    if (!repo?.ssh_public_key) return;
    await navigator.clipboard.writeText(repo.ssh_public_key);
    setCopied(true);
    setTimeout(() => setCopied(false), 1500);
  }

  async function saveScheduling() {
    await api.updateMe({ new_per_day: newPerDay, desired_retention: retention });
    onMeChange(await api.me());
    setMessage('Saved.');
    await syncNow();
  }

  return (
    <div className="settings">
      <section>
        <h2>Content repository</h2>
        <p className="muted small">
          Memo reads Markdown entries from this Git repo and never writes to it. For a private repo,
          use an SSH URL with a read-only deploy key, or an HTTPS URL with a read-only access token.
        </p>
        <form onSubmit={saveAndSync}>
          <label>
            Repository URL
            <input
              required
              value={url}
              onChange={(e) => setUrl(e.target.value)}
              placeholder="git@github.com:you/notes.git"
              autoCapitalize="off"
              autoCorrect="off"
            />
          </label>
          <label>
            Branch <span className="muted">(blank for the default branch)</span>
            <input value={branch} onChange={(e) => setBranch(e.target.value)} placeholder="main" />
          </label>
          {isSsh ? (
            <div className="field">
              <div className="field-label">Deploy key</div>
              {repo?.ssh_public_key && !pasting ? (
                <>
                  <p className="muted small">
                    Add this public key to the repo on GitHub under Settings → Deploy keys, with
                    write access left off.
                  </p>
                  <pre className="pubkey">{repo.ssh_public_key}</pre>
                  <div className="row">
                    <button type="button" onClick={() => void copyPublicKey()}>
                      {copied ? 'Copied' : 'Copy public key'}
                    </button>
                    <button type="button" onClick={() => setPasting(true)}>
                      Use another key
                    </button>
                    <button type="button" className="link" onClick={() => void removeKey()}>
                      Remove
                    </button>
                  </div>
                </>
              ) : (
                <>
                  <p className="muted small">
                    Generate a key here and add its public half to GitHub, or paste an existing
                    private key without a passphrase (the contents of e.g.{' '}
                    <code>~/.ssh/memo_deploy</code>).
                  </p>
                  <textarea
                    className="mono"
                    rows={5}
                    value={sshKey}
                    onChange={(e) => setSshKey(e.target.value)}
                    placeholder="-----BEGIN OPENSSH PRIVATE KEY-----"
                    autoComplete="off"
                    spellCheck={false}
                  />
                  <div className="row">
                    <button
                      type="button"
                      disabled={busy || !url || !status.online}
                      onClick={() => void generateKey()}
                    >
                      Generate a new key
                    </button>
                    {pasting && (
                      <button type="button" className="link" onClick={() => setPasting(false)}>
                        Cancel
                      </button>
                    )}
                  </div>
                </>
              )}
            </div>
          ) : (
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
          )}
          <button className="primary" disabled={busy || !status.online}>
            {busy ? 'Fetching…' : 'Save and fetch'}
          </button>
        </form>
        {message && <p className="message">{message}</p>}
        {repo && (
          <div className="muted small">
            {repo.last_synced_at && (
              <p>Content last fetched from Git {new Date(repo.last_synced_at).toLocaleString()}</p>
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

      <Notifications me={me} online={status.online} onMeChange={onMeChange} />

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
