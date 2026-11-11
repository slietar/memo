import { useCallback, useEffect, useState } from 'react';
import type { Rating } from '../api';
import * as store from '../db';
import { refreshPending, syncNow } from '../sync';
import { Markdown } from './Markdown';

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

const RELEARN_MINUTES = 10;

function formatInterval(days: number) {
  if (days < 1 / 24) return `${Math.round(days * 1440)}m`;
  if (days < 1) return `${Math.round(days * 24)}h`;
  if (days < 31) return `${Math.round(days)}d`;
  if (days < 365) return `${Math.round(days / 30)}mo`;
  return `${(days / 365).toFixed(1)}y`;
}

/** Notes show their title up front; don't repeat it when revealing the body. */
function stripTitle(body: string, title: string) {
  const [first, ...rest] = body.split('\n');
  return first.trim() === `# ${title}` ? rest.join('\n').trim() : body;
}

export function Review({ syncing }: { syncing: boolean }) {
  const [items, setItems] = useState<store.LocalItem[] | null>(null);
  const [revealed, setRevealed] = useState(false);
  const [doneToday, setDoneToday] = useState(0);

  const load = useCallback(async () => setItems(await store.dueItems()), []);

  useEffect(() => {
    void load();
  }, [load, syncing]);

  // Relearning cards come back after a few minutes; check periodically.
  useEffect(() => {
    const t = setInterval(() => void load(), 30_000);
    return () => clearInterval(t);
  }, [load]);

  const current = items?.[0];

  const rate = useCallback(
    async (rating: Rating) => {
      if (!current) return;
      const now = new Date();
      await store.recordReview(
        current,
        {
          id: crypto.randomUUID(),
          entry_id: current.entry.id,
          rating,
          reviewed_at: now.toISOString(),
        },
        rating === 1 ? new Date(now.getTime() + RELEARN_MINUTES * 60_000) : null,
      );
      setRevealed(false);
      setDoneToday((n) => n + 1);
      await load();
      await refreshPending();
      if (navigator.onLine) void syncNow();
    },
    [current, load],
  );

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!current || e.target instanceof HTMLInputElement) return;
      if (!revealed && (e.key === ' ' || e.key === 'Enter')) {
        e.preventDefault();
        setRevealed(true);
      } else if (revealed && ['1', '2', '3', '4'].includes(e.key)) {
        void rate(Number(e.key) as Rating);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [current, revealed, rate]);

  if (items === null) return <div className="empty">Loading…</div>;

  if (!current) {
    return (
      <div className="empty">
        <div className="empty-mark">✓</div>
        <h2>All caught up</h2>
        <p>{doneToday > 0 ? `${doneToday} reviewed this session.` : 'Nothing is due right now.'}</p>
      </div>
    );
  }

  const { entry, previews, state } = current;
  const isCard = entry.kind === 'card';
  const front = isCard ? (entry.prompt ?? '') : `# ${entry.title}`;
  const back = isCard ? entry.response : stripTitle(entry.body, entry.title);

  return (
    <div className="review">
      <div className="review-meta">
        <span>{items.length} due</span>
        <span className={`badge ${state ? '' : 'badge-new'}`}>{state ? entry.kind : 'new'}</span>
        {entry.tags.map((t) => (
          <span key={t} className="tag">
            #{t}
          </span>
        ))}
      </div>

      <article className="card" onClick={() => !revealed && setRevealed(true)}>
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
                {previews && <small>{formatInterval(previews[key])}</small>}
              </button>
            ))}
          </div>
        )}
      </div>
    </div>
  );
}
