import { useCallback, useEffect, useMemo, useState } from 'react';
import { api, type Rating } from '../api';
import * as store from '../db';
import { refreshPending, syncNow } from '../sync';
import { Markdown } from './Markdown';
import { faces } from '../faces';
import { isInCollection, treeLabel, treeOrder, withAncestors } from '../collections';
import { Practice } from './Practice';

const RATINGS: {
  rating: Rating;
  label: string;
  key: keyof NonNullable<store.LocalItem['previews']>;
}[] = [
  { rating: 1, label: 'Again', key: 'again' },
  { rating: 2, label: 'Hard', key: 'hard' },
  { rating: 3, label: 'Good', key: 'good' },
  { rating: 4, label: 'Easy', key: 'easy' },
];

// New cards are only learned on the "New" tab, as many as the user wants;
// "Review" is cards already seen that are due again.
type Mode = 'due' | 'new';
const MODES: { mode: Mode; label: string }[] = [
  { mode: 'due', label: 'Review' },
  { mode: 'new', label: 'New' },
];

const FILTER_KEY = 'memo.review-filter';

interface Filter {
  /** Empty string for every collection. */
  collection: string;
  mode: Mode;
}

function loadFilter(): Filter {
  try {
    const f = JSON.parse(localStorage.getItem(FILTER_KEY) ?? 'null');
    if (f && typeof f.collection === 'string')
      return { collection: f.collection, mode: f.mode === 'new' ? 'new' : 'due' };
  } catch {
    /* ignore */
  }
  return { collection: '', mode: 'due' };
}

function formatInterval(days: number) {
  if (days < 1 / 24) return `${Math.round(days * 1440)}m`;
  if (days < 1) return `${Math.round(days * 24)}h`;
  if (days < 31) return `${Math.round(days)}d`;
  if (days < 365) return `${Math.round(days / 30)}mo`;
  return `${(days / 365).toFixed(1)}y`;
}

export function Review({ syncing }: { syncing: boolean }) {
  const [items, setItems] = useState<store.LocalItem[] | null>(null);
  const [revealed, setRevealed] = useState(false);
  const [doneToday, setDoneToday] = useState(0);
  const [filter, setFilterState] = useState<Filter>(loadFilter);
  // Random extra cards once the real review is done. Not saved: a reload goes
  // back to the real review.
  const [practising, setPractising] = useState(false);
  // Show requeued ("Again") cards before the rest of the tab, for when the
  // user won't get to the end of it (typically on "New").
  const [retryFirst, setRetryFirst] = useState(false);
  // Every enabled collection, so the picker lists one even when nothing from
  // it is queued (e.g. just added). Refetched after each sync.
  const [allCollections, setAllCollections] = useState<string[]>([]);

  useEffect(() => {
    if (syncing) return;
    api
      .collections()
      .then((r) => setAllCollections(r.collections.filter((c) => c.enabled).map((c) => c.name)))
      .catch(() => {});
  }, [syncing]);

  function setFilter(f: Partial<Filter>) {
    const next = { ...filter, ...f };
    // Switching collection keeps practising there; anything else is a way back
    // to the real review.
    if (f.mode !== undefined || f.collection === undefined) setPractising(false);
    setRetryFirst(false);
    setFilterState(next);
    setRevealed(false);
    try {
      localStorage.setItem(FILTER_KEY, JSON.stringify(next));
    } catch {
      /* ignore */
    }
  }

  const load = useCallback(async () => setItems(await store.dueItems()), []);

  useEffect(() => {
    void load();
  }, [load, syncing]);

  // Cards due later in the day become due; check periodically.
  useEffect(() => {
    const t = setInterval(() => void load(), 30_000);
    return () => clearInterval(t);
  }, [load]);

  // Items for the chosen tab, in every collection: the picker counts them.
  const inMode = useMemo(
    () => items?.filter((it) => (filter.mode === 'new') === store.isNew(it)) ?? null,
    [items, filter.mode],
  );
  // Items in the chosen collection, before the new/review split, so the tabs
  // can show counts.
  const inCollection = useMemo(
    () => items?.filter((it) => isInCollection(it.entry.collection, filter.collection)) ?? null,
    [items, filter.collection],
  );
  const counts = useMemo(() => {
    const isNew = inCollection?.filter(store.isNew).length ?? 0;
    return { new: isNew, due: (inCollection?.length ?? 0) - isNew };
  }, [inCollection]);
  const visible = useMemo(() => {
    const v =
      inMode?.filter((it) => isInCollection(it.entry.collection, filter.collection)) ?? null;
    if (!v || !retryFirst) return v;
    return [...v.filter((it) => it.requeuedAt), ...v.filter((it) => !it.requeuedAt)];
  }, [inMode, filter.collection, retryFirst]);
  const requeued = visible?.filter((it) => it.requeuedAt).length ?? 0;

  // Every enabled collection with its count for the chosen tab (a folder
  // counts what's inside it too), plus the selected one so the picker never
  // loses it. In tree order, with nested folders indented.
  const collections = useMemo(() => {
    const byName = new Map<string, number>();
    for (const it of inMode ?? []) {
      const c = it.entry.collection;
      if (c) for (const name of withAncestors(c)) byName.set(name, (byName.get(name) ?? 0) + 1);
    }
    if (filter.collection && !byName.has(filter.collection)) byName.set(filter.collection, 0);
    for (const c of allCollections) if (!byName.has(c)) byName.set(c, 0);
    const listed = new Set(byName.keys());
    return [...byName]
      .sort(([a], [b]) => treeOrder(a, b))
      .map(([name, n]) => ({ name, n, ...treeLabel(name, listed) }));
  }, [inMode, filter.collection, allCollections]);

  const current = visible?.[0];

  const rate = useCallback(
    async (rating: Rating) => {
      if (!current) return;
      const now = new Date();
      await store.recordReview(current, {
        id: crypto.randomUUID(),
        entry_id: current.entry.id,
        rating,
        reviewed_at: now.toISOString(),
      });
      setRevealed(false);
      setDoneToday((n) => n + 1);
      // Last requeued card done: later "Again"s go back to the end.
      if (current.requeuedAt && rating !== 1 && requeued <= 1) setRetryFirst(false);
      await load();
      await refreshPending();
      if (navigator.onLine) void syncNow();
    },
    [current, load, requeued],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (
        practising ||
        !current ||
        e.target instanceof HTMLInputElement ||
        e.target instanceof HTMLSelectElement
      )
        return;
      if (!revealed && (e.key === ' ' || e.key === 'Enter')) {
        e.preventDefault();
        setRevealed(true);
      } else if (revealed && ['1', '2', '3', '4'].includes(e.key)) {
        void rate(Number(e.key) as Rating);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [practising, current, revealed, rate]);

  if (items === null || inMode === null || visible === null)
    return <div className="empty">Loading…</div>;

  // Cards for this tab hidden by the collection filter.
  const hidden = inMode.length - visible.length;
  const toolbar = (
    <div className="review-toolbar">
      <select
        aria-label="Collection"
        value={filter.collection}
        onChange={(e) => setFilter({ collection: e.target.value })}
      >
        <option value="">All collections ({inMode.length})</option>
        {collections.map(({ name, n, label, depth }) => (
          <option key={name} value={name}>
            {'\u00a0\u00a0\u00a0'.repeat(depth)}
            {label} ({n})
          </option>
        ))}
      </select>
      <div className="segmented" role="radiogroup" aria-label="Cards to show">
        {MODES.map(({ mode, label }) => (
          <button
            key={mode}
            role="radio"
            aria-checked={filter.mode === mode}
            className={filter.mode === mode ? 'active' : ''}
            onClick={() => setFilter({ mode })}
          >
            {label} <span className="count">{counts[mode]}</span>
          </button>
        ))}
      </div>
    </div>
  );

  if (practising) {
    const due = counts.due;
    return (
      <div className="review">
        {toolbar}
        {due > 0 && (
          <div className="practice-due">
            {due} {due === 1 ? 'card is' : 'cards are'} due again.{' '}
            <button className="link" onClick={() => setPractising(false)}>
              Back to review
            </button>
          </div>
        )}
        <Practice
          key={filter.collection}
          collection={filter.collection}
          onExit={() => setPractising(false)}
        />
      </div>
    );
  }

  const where = filter.collection ? ` in ${filter.collection}` : '';
  const hiddenNote =
    hidden > 0 ? `${hidden} ${hidden === 1 ? 'card is' : 'cards are'} in other collections.` : null;
  const showEverything = hidden > 0 && (
    <button onClick={() => setFilter({ collection: '' })}>Show all collections</button>
  );

  if (!current && filter.mode === 'new') {
    return (
      <div className="review">
        {toolbar}
        <div className="empty">
          <div className="empty-mark">✓</div>
          <h2>No new cards</h2>
          <p>
            {doneToday > 0 && `${doneToday} reviewed this session. `}
            {hiddenNote ?? `You've seen every card${where}.`}
          </p>
          <div className="empty-actions">
            <button className="primary" onClick={() => setFilter({ mode: 'due' })}>
              Back to review
            </button>
            {showEverything}
          </div>
        </div>
      </div>
    );
  }

  if (!current) {
    return (
      <div className="review">
        {toolbar}
        <div className="empty">
          <div className="empty-mark">✓</div>
          <h2>All caught up</h2>
          <p>
            {doneToday > 0 && `${doneToday} reviewed this session. `}
            {hiddenNote ?? (doneToday === 0 && `Nothing is due${where} right now.`)}
          </p>
          <div className="empty-actions">
            {counts.new > 0 && (
              <button className="primary" onClick={() => setFilter({ mode: 'new' })}>
                Learn new cards ({counts.new})
              </button>
            )}
            <button className={counts.new > 0 ? '' : 'primary'} onClick={() => setPractising(true)}>
              Keep reviewing
            </button>
            {showEverything}
          </div>
          <p className="hint">
            “Keep reviewing” shows random cards you've seen before
            {where ? ` from ${filter.collection}` : ''}. They won't change your schedule.
          </p>
        </div>
      </div>
    );
  }

  const { entry, previews, state } = current;
  const { isCard, front, back } = faces(entry);

  return (
    <div className="review">
      {toolbar}
      <div className="review-meta">
        <span>
          {visible.length} left
          {requeued > 0 && (
            <>
              {' · '}
              {requeued} to retry
              {!current.requeuedAt && (
                <>
                  {' · '}
                  <button className="link" onClick={() => setRetryFirst(true)}>
                    Retry now
                  </button>
                </>
              )}
            </>
          )}
        </span>
      </div>
      <div
        className="progress"
        role="progressbar"
        aria-label="Session progress"
        aria-valuemin={0}
        aria-valuemax={doneToday + visible.length}
        aria-valuenow={doneToday}
      >
        <span style={{ width: `${(100 * doneToday) / (doneToday + visible.length)}%` }} />
      </div>

      <article className="card" onClick={() => !revealed && setRevealed(true)}>
        <header className="card-head">
          <span>{entry.collection ?? 'Unfiled'}</span>
          <span className={state ? 'card-kind' : 'card-kind card-kind-new'}>
            {state ? entry.kind : 'new'}
          </span>
        </header>
        <Markdown>{front}</Markdown>
        {revealed && back && (
          <>
            <hr className="divider" />
            <Markdown>{back}</Markdown>
          </>
        )}
      </article>

      <div className="actions">
        {!revealed ? (
          <button className="primary wide" onClick={() => setRevealed(true)}>
            Show {isCard ? 'answer' : 'note'} <kbd>Space</kbd>
          </button>
        ) : (
          <div className="ratings">
            {RATINGS.map(({ rating, label, key }) => (
              <button
                key={rating}
                className={`rating rating-${key}`}
                onClick={() => void rate(rating)}
              >
                <span>
                  {label} <kbd>{rating}</kbd>
                </span>
                {key === 'again' ? (
                  <small>at the end</small>
                ) : (
                  previews && <small>{formatInterval(previews[key])}</small>
                )}
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
