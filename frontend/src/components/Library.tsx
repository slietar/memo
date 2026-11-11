import { useEffect, useState } from 'react';
import { api, type Entry, type EntrySummary } from '../api';
import { Markdown } from './Markdown';

export function Library() {
  const [query, setQuery] = useState('');
  const [entries, setEntries] = useState<EntrySummary[] | null>(null);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Entry | null>(null);

  useEffect(() => {
    const t = setTimeout(() => {
      api
        .entries({ q: query.trim() || undefined })
        .then((r) => {
          setEntries(r.entries);
          setError(null);
        })
        .catch(() => setError('The library needs a connection.'));
    }, 200);
    return () => clearTimeout(t);
  }, [query]);

  if (open) {
    return (
      <div className="library-entry">
        <button className="link" onClick={() => setOpen(null)}>
          ← Back
        </button>
        <p className="muted small">{open.path}</p>
        {open.kind === 'card' ? (
          <>
            <Markdown>{open.prompt ?? ''}</Markdown>
            <hr className="divider" />
            <Markdown>{open.response ?? ''}</Markdown>
          </>
        ) : (
          <Markdown>{open.body}</Markdown>
        )}
      </div>
    );
  }

  return (
    <div className="library">
      <input
        type="search"
        placeholder="Search entries"
        value={query}
        onChange={(e) => setQuery(e.target.value)}
      />
      {error && <p className="muted">{error}</p>}
      <ul className="entry-list">
        {entries?.map((e) => (
          <li key={e.id} onClick={() => api.entry(e.id).then((r) => setOpen(r.entry))}>
            <div className="entry-title">{e.title}</div>
            <div className="muted small">
              {e.kind} · {e.due ? `due ${new Date(e.due).toLocaleDateString()}` : 'new'}
              {e.tags.length > 0 && ` · ${e.tags.map((t) => `#${t}`).join(' ')}`}
            </div>
          </li>
        ))}
      </ul>
      {entries?.length === 0 && <p className="muted">No entries. Connect a repo in Settings.</p>}
    </div>
  );
}
