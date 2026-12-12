import { useEffect, useMemo, useState } from 'react';
import { api, ApiError, GITHUB_SIGN_IN_URL, type GitHubRepos, type Me, type Repo } from '../api';
import { syncNow, type SyncStatus } from '../sync';
import { Notifications } from './Notifications';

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
  const [choices, setChoices] = useState<GitHubRepos | null>(null);
  const [filter, setFilter] = useState('');
  const [picked, setPicked] = useState('');
  const [branch, setBranch] = useState('');
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);
  /** The GitHub token is gone or revoked: only signing in again helps. */
  const [reauth, setReauth] = useState(false);
  /** Why the list of GitHub repos couldn't be loaded. */
  const [listError, setListError] = useState<string | null>(null);
  const [retention, setRetention] = useState(me.desired_retention);

  function showError(err: unknown) {
    if (err instanceof ApiError && err.code === 'github_reauth') setReauth(true);
    setMessage((err as Error).message);
  }

  useEffect(() => {
    api
      .repo()
      .then((r) => {
        setRepo(r);
        setPicked(r?.full_name ?? '');
        setBranch(r?.branch ?? '');
      })
      .catch(() => setMessage('Settings need a connection.'));
    api
      .githubRepos()
      .then(setChoices)
      .catch((err) => {
        if (err instanceof ApiError && err.code === 'github_reauth') setReauth(true);
        setListError(
          navigator.onLine
            ? `Couldn't load your repositories: ${(err as Error).message}`
            : 'Your repositories need a connection.',
        );
      });
  }, []);

  const shown = useMemo(() => {
    const q = filter.trim().toLowerCase();
    const all = choices?.repos ?? [];
    return q ? all.filter((r) => r.full_name.toLowerCase().includes(q)) : all;
  }, [choices, filter]);
  const pickedRepo = choices?.repos.find((r) => r.full_name === picked);
  /** The saved repo, when GitHub no longer lists it (access removed). */
  const savedMissing =
    choices && repo && !choices.repos.some((r) => r.full_name === repo.full_name);

  async function saveAndSync(e: React.FormEvent) {
    e.preventDefault();
    if (!picked) return;
    setBusy(true);
    setMessage(null);
    try {
      await api.putRepo({ full_name: picked, branch: branch.trim() || null });
      const report = await api.syncRepo();
      setMessage(
        `Imported ${report.imported} entries from ${report.commit.slice(0, 7)}` +
          (report.warnings.length ? `, ${report.warnings.length} skipped.` : '.'),
      );
      await syncNow();
    } catch (err) {
      showError(err);
    } finally {
      setRepo(await api.repo().catch(() => null));
      setBusy(false);
    }
  }

  async function saveScheduling() {
    await api.updateMe({ desired_retention: retention });
    onMeChange(await api.me());
    setMessage('Saved.');
    await syncNow();
  }

  return (
    <div className="settings">
      <h1 className="page-title">Settings</h1>
      <section>
        <h2>Content repository</h2>
        <p className="muted small">
          Memo reads Markdown entries from one of your GitHub repos and never writes to it.
        </p>
        <form onSubmit={saveAndSync}>
          {choices === null && !listError && <p className="muted small">Loading your repos…</p>}
          {listError && <p className="error small">{listError}</p>}
          {savedMissing && (
            <p className="error small">
              Memo can no longer see <strong>{repo.full_name}</strong> on GitHub. Give it access
              again, or pick another repository.
            </p>
          )}
          {choices && (
            <>
              {choices.repos.length > 8 && (
                <input
                  type="search"
                  value={filter}
                  onChange={(e) => setFilter(e.target.value)}
                  placeholder="Find a repository"
                  aria-label="Find a repository"
                  autoCapitalize="off"
                  autoCorrect="off"
                />
              )}
              {choices.repos.length === 0 ? (
                <p className="muted small">Memo can't see any of your repositories yet.</p>
              ) : (
                <ul className="repo-list" role="listbox" aria-label="Repository">
                  {shown.map((r) => (
                    <li key={r.full_name}>
                      <button
                        type="button"
                        role="option"
                        aria-selected={r.full_name === picked}
                        className={r.full_name === picked ? 'selected' : ''}
                        onClick={() => setPicked(r.full_name)}
                      >
                        <span className="repo-name">{r.full_name}</span>
                        {r.private && <span className="badge">Private</span>}
                        {r.description && (
                          <span className="muted small repo-description">{r.description}</span>
                        )}
                      </button>
                    </li>
                  ))}
                </ul>
              )}
              {choices.install_url && (
                <p className="muted small">
                  Missing a repo?{' '}
                  <a href={choices.install_url} target="_blank" rel="noreferrer">
                    Choose which repos Memo can read on GitHub
                  </a>
                  , then come back to this page.
                </p>
              )}
            </>
          )}
          <label>
            Branch <span className="muted">(blank for the default branch)</span>
            <input
              value={branch}
              onChange={(e) => setBranch(e.target.value)}
              placeholder={pickedRepo?.default_branch ?? 'main'}
              autoCapitalize="off"
              autoCorrect="off"
            />
          </label>
          <button className="primary" disabled={busy || !picked || !status.online}>
            {busy ? 'Fetching…' : 'Save and fetch'}
          </button>
        </form>
        {reauth && (
          // No sign-out first: that would drop reviews not yet uploaded.
          <button type="button" onClick={() => location.assign(GITHUB_SIGN_IN_URL)}>
            Sign in with GitHub again
          </button>
        )}
        {message && <p className="message">{message}</p>}
        {repo && (
          <div className="muted small">
            {repo.last_synced_at && (
              <p>
                Content last fetched from <strong>{repo.full_name}</strong>{' '}
                {new Date(repo.last_synced_at).toLocaleString()}
              </p>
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
          Signed in as <strong>{me.github_login ?? me.username}</strong>
          {me.github_login && ' with GitHub'}.{' '}
          {status.pending > 0 && `${status.pending} review(s) not yet uploaded.`}
        </p>
        <button onClick={onLogout}>Sign out</button>
      </section>
    </div>
  );
}
