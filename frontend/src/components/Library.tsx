import {
  type CSSProperties,
  useCallback,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
} from 'react';
import { api, type Collection, type Entry, type EntrySummary } from '../api';
import { isInCollection, treeLabel } from '../collections';
import { syncNow } from '../sync';
import { Markdown } from './Markdown';

export function Library() {
  const [query, setQuery] = useState('');
  const [entries, setEntries] = useState<EntrySummary[] | null>(null);
  // When the list was loaded, to tell what's due.
  const [loadedAt, setLoadedAt] = useState(0);
  const [collections, setCollections] = useState<Collection[]>([]);
  const [error, setError] = useState<string | null>(null);
  const [open, setOpen] = useState<Entry | null>(null);
  // On narrow screens the list is hidden while an entry is open, which loses
  // the page's scroll position. Remember it and put it back on "Back".
  const listScroll = useRef<number | null>(null);

  async function openEntry(id: string) {
    const r = await api.entry(id);
    if (!open) listScroll.current = window.scrollY;
    setOpen(r.entry);
  }

  function closeEntry() {
    setOpen(null);
  }

  useLayoutEffect(() => {
    if (window.matchMedia('(min-width: 900px)').matches) return;
    if (open) {
      window.scrollTo(0, 0);
    } else if (listScroll.current !== null) {
      window.scrollTo(0, listScroll.current);
      listScroll.current = null;
    }
  }, [open]);

  const loadEntries = useCallback(async (q: string) => {
    try {
      const r = await api.entries({ q: q.trim() || undefined });
      setEntries(r.entries);
      setLoadedAt(Date.now());
      setError(null);
    } catch {
      setError('The library needs a connection.');
    }
  }, []);

  useEffect(() => {
    api
      .collections()
      .then((r) => setCollections(r.collections))
      .catch(() => {});
  }, []);

  useEffect(() => {
    const t = setTimeout(() => void loadEntries(query), 200);
    return () => clearTimeout(t);
  }, [query, loadEntries]);

  // Switching a folder switches everything inside it too.
  async function toggle(c: Collection) {
    const enabled = !c.enabled;
    const before = collections;
    setCollections((cs) => cs.map((x) => (isInCollection(x.name, c.name) ? { ...x, enabled } : x)));
    try {
      await api.setCollection(c.name, enabled);
      await loadEntries(query);
      // Counts changed with what's enabled.
      void api
        .collections()
        .then((r) => setCollections(r.collections))
        .catch(() => {});
      // Refresh the offline review queue to match.
      void syncNow();
    } catch {
      setCollections(before);
      setError('Changing collections needs a connection.');
    }
  }

  const dueNow = collections
    .filter((c) => !c.name.includes('/'))
    .reduce((n, c) => n + c.due_now, 0);
  const listed = new Set(collections.map((c) => c.name));

  return (
    <div className={`library ${open ? 'has-open' : ''}`}>
      <div className="library-list">
        <header className="page-head">
          {entries && (
            <p className="eyebrow">
              {entries.length} {entries.length === 1 ? 'entry' : 'entries'}
              {dueNow > 0 && ` · ${dueNow} due`}
            </p>
          )}
          <h1 className="page-title">Library</h1>
        </header>
        {collections.length > 0 && (
          <section className="collections">
            <h2>Collections</h2>
            <ul>
              {collections.map((c) => {
                const { label, depth } = treeLabel(c.name, listed);
                return (
                  <li key={c.name}>
                    <label className="switch-row" style={{ '--depth': depth } as CSSProperties}>
                      <span>
                        <span className={`collection-name ${depth > 0 ? 'nested' : ''}`}>
                          {label}
                        </span>
                        <span className="muted small">
                          {' '}
                          {c.entries} {c.entries === 1 ? 'entry' : 'entries'}
                          {c.enabled && c.due_now > 0 && ` · ${c.due_now} due`}
                        </span>
                      </span>
                      <input
                        type="checkbox"
                        role="switch"
                        className="switch"
                        checked={c.enabled}
                        onChange={() => void toggle(c)}
                      />
                    </label>
                  </li>
                );
              })}
            </ul>
          </section>
        )}

        <input
          type="search"
          placeholder="Search entries"
          value={query}
          onChange={(e) => setQuery(e.target.value)}
        />
        {error && <p className="muted">{error}</p>}
        <ul className="entry-list">
          {entries?.map((e) => (
            <li
              key={e.id}
              className={`${e.enabled ? '' : 'disabled'} ${open?.id === e.id ? 'selected' : ''}`}
              onClick={() => void openEntry(e.id)}
            >
              <div className="entry-title">{e.title}</div>
              <div className="muted small">
                {e.collection && `${e.collection} · `}
                {e.kind} · <DueLabel due={e.due} now={loadedAt} />
              </div>
            </li>
          ))}
        </ul>
        {entries?.length === 0 && <p className="muted">No entries. Connect a repo in Settings.</p>}
      </div>

      <div className="library-detail">
        {open ? (
          <div className="library-entry">
            <button className="link back" onClick={closeEntry}>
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
        ) : (
          <div className="library-placeholder muted">Select an entry to read it.</div>
        )}
      </div>
    </div>
  );
}

/** "due now" and "due today" stand out; later dates are short ("due Dec 19"). */
function DueLabel({ due, now }: { due: string | null; now: number }) {
  if (!due) return <>new</>;
  const d = new Date(due);
  const endOfToday = new Date(now);
  endOfToday.setHours(23, 59, 59, 999);
  if (d.getTime() <= now) return <span className="due-now">due now</span>;
  if (d <= endOfToday) return <span className="due-now">due today</span>;
  const sameYear = d.getFullYear() === endOfToday.getFullYear();
  return (
    <>
      due{' '}
      {d.toLocaleDateString(undefined, {
        month: 'short',
        day: 'numeric',
        year: sameYear ? undefined : 'numeric',
      })}
    </>
  );
}
