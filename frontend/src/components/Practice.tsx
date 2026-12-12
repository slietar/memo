import { useCallback, useEffect, useRef, useState } from 'react';
import { api, type Entry } from '../api';
import { faces } from '../faces';
import * as store from '../db';
import { Markdown } from './Markdown';

/** A missed card comes back after this many others. */
const AGAIN_GAP = 4;

function shuffle<T>(xs: T[]): T[] {
  const a = [...xs];
  for (let i = a.length - 1; i > 0; i--) {
    const j = Math.floor(Math.random() * (i + 1));
    [a[i], a[j]] = [a[j], a[i]];
  }
  return a;
}

/**
 * Extra practice once nothing is due: random cards that have been seen before,
 * from the chosen collection. These reviews are not sent to the server and
 * don't change any schedule, so practising early never pushes a card's next
 * real review further out or muddies the FSRS history.
 */
export function Practice({
  collection,
  onExit,
}: {
  /** Empty string for every collection. */
  collection: string;
  onExit: () => void;
}) {
  const [deck, setDeck] = useState<string[] | null>(null);
  const [size, setSize] = useState(0);
  const [entry, setEntry] = useState<Entry | null>(null);
  const [revealed, setRevealed] = useState(false);
  const [done, setDone] = useState(0);
  const [error, setError] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const cache = useRef(new Map<string, Promise<Entry>>());

  // Build a shuffled deck of everything already seen in this collection,
  // leaving out whatever the real review has due right now.
  useEffect(() => {
    let cancelled = false;
    Promise.all([api.entries({ collection: collection || undefined }), store.dueItems()])
      .then(([r, dueNow]) => {
        if (cancelled) return;
        const skip = new Set(dueNow.map((it) => it.entry.id));
        const ids = r.entries
          .filter((e) => e.enabled && e.due !== null && !skip.has(e.id))
          .map((e) => e.id);
        setDeck(shuffle(ids));
        setSize(ids.length);
      })
      .catch(() => !cancelled && setError('Practice needs a connection.'));
    return () => {
      cancelled = true;
    };
  }, [collection, round]);

  const fetchEntry = useCallback((id: string) => {
    let p = cache.current.get(id);
    if (!p) {
      p = api.entry(id).then((r) => r.entry);
      p.catch(() => cache.current.delete(id));
      cache.current.set(id, p);
    }
    return p;
  }, []);

  const currentId = deck?.[0];
  const nextId = deck?.[1];
  useEffect(() => {
    if (!currentId) return;
    let cancelled = false;
    fetchEntry(currentId)
      .then((e) => !cancelled && setEntry(e))
      .catch(() => !cancelled && setError('Practice needs a connection.'));
    // Have the next card ready so moving on is instant.
    if (nextId) fetchEntry(nextId).catch(() => {});
    return () => {
      cancelled = true;
    };
  }, [currentId, nextId, fetchEntry]);

  const answer = useCallback((knewIt: boolean) => {
    setRevealed(false);
    setDone((n) => n + 1);
    setDeck((d) => {
      if (!d || d.length === 0) return d;
      const [head, ...rest] = d;
      if (knewIt) return rest;
      return [...rest.slice(0, AGAIN_GAP), head, ...rest.slice(AGAIN_GAP)];
    });
  }, []);

  function reshuffle() {
    setDeck(null);
    setDone(0);
    setRound((r) => r + 1);
  }

  const shown = entry && entry.id === currentId ? entry : null;

  useEffect(() => {
    const onKey = (e: KeyboardEvent) => {
      if (!shown || e.target instanceof HTMLInputElement || e.target instanceof HTMLSelectElement)
        return;
      if (!revealed && (e.key === ' ' || e.key === 'Enter')) {
        e.preventDefault();
        setRevealed(true);
      } else if (revealed && e.key === '1') {
        answer(false);
      } else if (revealed && ['2', '3', '4'].includes(e.key)) {
        answer(true);
      }
    };
    window.addEventListener('keydown', onKey);
    return () => window.removeEventListener('keydown', onKey);
  }, [shown, revealed, answer]);

  if (error) {
    return (
      <div className="empty">
        <h2>Can't practise right now</h2>
        <p>{error}</p>
        <button onClick={onExit}>Back</button>
      </div>
    );
  }

  if (deck === null) return <div className="empty">Shuffling…</div>;

  if (deck.length === 0) {
    return (
      <div className="empty">
        <div className="empty-mark">✓</div>
        <h2>{size === 0 ? 'Nothing to practise yet' : 'Went through them all'}</h2>
        <p>
          {size === 0
            ? 'Cards show up here once you have reviewed them at least once.'
            : `${done} practised. None of this changed your schedule.`}
        </p>
        <div className="empty-actions">
          {size > 0 && (
            <button className="primary" onClick={reshuffle}>
              Shuffle again
            </button>
          )}
          <button onClick={onExit}>Done</button>
        </div>
      </div>
    );
  }

  if (!shown) return <div className="empty">Loading…</div>;

  const { isCard, front, back } = faces(shown);

  return (
    <>
      <div className="review-meta">
        <span>{deck.length} left</span>
        <span className="badge badge-practice" title="These reviews don't change your schedule">
          practice
        </span>
        <button className="link meta-end" onClick={onExit}>
          Stop
        </button>
      </div>

      <article className="card" onClick={() => !revealed && setRevealed(true)}>
        <header className="card-head">
          <span>{shown.collection ?? 'Unfiled'}</span>
          <span className="card-kind">{shown.kind}</span>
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
          <div className="ratings ratings-practice">
            <button className="rating rating-again" onClick={() => answer(false)}>
              <span>
                Again <kbd>1</kbd>
              </span>
              <small>see it again soon</small>
            </button>
            <button className="rating rating-good" onClick={() => answer(true)}>
              <span>
                Got it <kbd>2</kbd>
              </span>
              <small>next card</small>
            </button>
          </div>
        )}
      </div>
    </>
  );
}
