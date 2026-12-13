import { useEffect, useLayoutEffect, useMemo, useRef, useState } from 'react';
import { api, type StatsDetails } from '../api';
import { treeLabel, treeOrder } from '../collections';

const RANGES = [
  { days: 7, label: 'Week', words: 'the last 7 days' },
  { days: 30, label: 'Month', words: 'the last 30 days' },
  { days: 365, label: 'Year', words: 'the last year' },
  { days: 0, label: 'All', words: 'all time' },
] as const;

const FILTER_KEY = 'memo.stats';
/** Fewer tested reviews than this and retention is too noisy to judge. */
const MIN_FOR_VERDICT = 20;
const MONTHS = ['Jan', 'Feb', 'Mar', 'Apr', 'May', 'Jun', 'Jul', 'Aug', 'Sep', 'Oct', 'Nov', 'Dec'];

interface Filter {
  collection: string;
  days: number;
}

function loadFilter(): Filter {
  try {
    const f = JSON.parse(localStorage.getItem(FILTER_KEY) ?? 'null');
    if (f && typeof f.collection === 'string' && RANGES.some((r) => r.days === f.days)) return f;
  } catch {
    /* ignore */
  }
  return { collection: '', days: 30 };
}

const pct = (x: number | null) => (x === null ? '–' : `${Math.round(x * 100)}%`);
const num = (n: number) => n.toLocaleString();
const plural = (n: number, one: string, many = `${one}s`) => `${num(n)} ${n === 1 ? one : many}`;

export function Stats() {
  const [filter, setFilterState] = useState(loadFilter);
  // The figures and the filter they were fetched for.
  const [loaded, setLoaded] = useState<{ key: string; stats: StatsDetails } | null>(null);
  const [collections, setCollections] = useState<string[]>([]);
  const [error, setError] = useState<string | null>(null);

  function setFilter(patch: Partial<Filter>) {
    const f = { ...filter, ...patch };
    setFilterState(f);
    localStorage.setItem(FILTER_KEY, JSON.stringify(f));
  }

  useEffect(() => {
    api
      .collections()
      .then((r) => setCollections(r.collections.filter((c) => c.enabled).map((c) => c.name)))
      .catch(() => {});
  }, []);

  const key = `${filter.collection}|${filter.days}`;

  useEffect(() => {
    let live = true;
    api
      .statsDetails({ collection: filter.collection || undefined, days: filter.days })
      .then((s) => {
        if (!live) return;
        setLoaded({ key: `${filter.collection}|${filter.days}`, stats: s });
        setError(null);
      })
      .catch(() => live && setError('Statistics need a connection.'));
    return () => {
      live = false;
    };
  }, [filter.collection, filter.days]);

  const options = useMemo(() => {
    const names = [...collections];
    if (filter.collection && !names.includes(filter.collection)) names.push(filter.collection);
    names.sort(treeOrder);
    const listed = new Set(names);
    return names.map((name) => ({ name, ...treeLabel(name, listed) }));
  }, [collections, filter.collection]);

  // While another filter loads, its old figures stay up, faded; if it can't
  // load, they go, rather than show under the wrong labels.
  const stale = loaded !== null && loaded.key !== key;
  const stats = stale && error ? null : (loaded?.stats ?? null);

  // Words for the period the figures on screen are for.
  const range =
    RANGES.find((r) => r.days === (stats ? (stats.days ?? 0) : filter.days)) ?? RANGES[1];

  const toolbar = (
    <div className="review-toolbar stats-toolbar">
      <select
        aria-label="Collection"
        value={filter.collection}
        onChange={(e) => setFilter({ collection: e.target.value })}
      >
        <option value="">All collections</option>
        {options.map(({ name, label, depth }) => (
          <option key={name} value={name}>
            {'   '.repeat(depth)}
            {label}
          </option>
        ))}
      </select>
      <div className="segmented" role="radiogroup" aria-label="Period">
        {RANGES.map((r) => (
          <button
            key={r.days}
            role="radio"
            aria-checked={filter.days === r.days}
            className={filter.days === r.days ? 'active' : ''}
            onClick={() => setFilter({ days: r.days })}
          >
            {r.label}
          </button>
        ))}
      </div>
    </div>
  );

  const head = (
    <div className="page-head">
      <p className="eyebrow">
        {stats
          ? `${plural(stats.cards.total, 'entry', 'entries')} · ${plural(
              stats.by_collection.length,
              'folder',
            )}`
          : ' '}
      </p>
      <h1 className="page-title">Statistics</h1>
    </div>
  );

  if (!stats)
    return (
      <div className="stats">
        {head}
        {toolbar}
        <p className="empty">{error ?? 'Loading…'}</p>
      </div>
    );

  const { retention, period, cards, today, streak } = stats;

  return (
    <div className={stale ? 'stats stale' : 'stats'} aria-busy={stale}>
      {head}
      {toolbar}
      {error && <p className="message error">{error}</p>}

      <div className="stats-summary">
        <div>
          <strong>{num(today.reviews)}</strong>
          <span>reviewed today{today.new ? ` · ${num(today.new)} new` : ''}</span>
        </div>
        <div>
          <strong>
            {num(streak.current)} <small>{streak.current === 1 ? 'day' : 'days'}</small>
          </strong>
          <span>streak · best {num(streak.best)}</span>
        </div>
        <div>
          <strong>{pct(retention.rate)}</strong>
          <span>retention · target {pct(stats.target_retention)}</span>
        </div>
        <div>
          <strong>{num(today.due_tomorrow)}</strong>
          <span>due tomorrow</span>
        </div>
      </div>

      <div className="stats-grid">
        <Activity stats={stats} />
        <Retention stats={stats} rangeWords={range.words} />
        <Forecast forecast={stats.forecast} />

        <section className="stats-section">
          <h2>How you answer</h2>
          <Ratings ratings={period.ratings} />
          <p className="stats-note">
            {plural(period.reviews, 'review')} in {range.words}, on{' '}
            {plural(period.active_days, 'day')}
            {period.days ? ` of ${num(period.days)}` : ''}.
          </p>
        </section>

        <section className="stats-section">
          <h2>Entries</h2>
          <CardStates cards={cards} />
        </section>

        {stats.by_collection.length > 0 && (
          <section className="stats-section">
            <h2>By folder</h2>
            <ul className="stats-rows">
              {stats.by_collection.map((c) => (
                <li key={c.name}>
                  <div>
                    <span className="stats-row-title">{c.name || 'Top level'}</span>
                    <span className="muted small">
                      {plural(c.cards, 'entry', 'entries')} · {num(c.mature)} mature ·{' '}
                      {plural(c.reviews, 'review')}
                    </span>
                  </div>
                  <span className="stats-meter" aria-hidden="true">
                    <span style={{ width: `${(c.retention ?? 0) * 100}%` }} />
                  </span>
                  <span className="stats-figure" title="Retention in this period">
                    {pct(c.retention)}
                  </span>
                </li>
              ))}
            </ul>
            <p className="stats-note">Right: share of due entries remembered in {range.words}.</p>
          </section>
        )}

        <section className="stats-section">
          <h2>Hardest entries</h2>
          {stats.hardest.length === 0 ? (
            <p className="stats-note">Nothing forgotten yet.</p>
          ) : (
            <ul className="stats-rows">
              {stats.hardest.map((h) => (
                <li key={h.id}>
                  <div>
                    <span className="stats-row-title">{h.title}</span>
                    <span className="muted small">
                      {h.collection ? `${h.collection} · ` : ''}
                      <span className="due-now">{plural(h.lapses, 'lapse')}</span>
                      {h.recall !== null && ` · recall now ${pct(h.recall)}`}
                    </span>
                  </div>
                </li>
              ))}
            </ul>
          )}
        </section>
      </div>
    </div>
  );
}

function Retention({ stats, rangeWords }: { stats: StatsDetails; rangeWords: string }) {
  const { retention, target_retention: target } = stats;
  // The meter spans 70% to 100%: below that, the bar is just empty.
  const pos = (x: number) => `${Math.min(100, Math.max(0, ((x - 0.7) / 0.3) * 100))}%`;
  const verdict =
    retention.rate === null || retention.count < MIN_FOR_VERDICT
      ? `Not enough reviews in ${rangeWords} to compare with your target yet.`
      : Math.abs(retention.rate - target) <= 0.02
        ? 'On target: intervals fit your memory well.'
        : retention.rate < target
          ? 'Under target: Memo is spacing reviews a little too far apart for you.'
          : 'Above target: you could raise the gaps, and review less, by lowering the target.';
  const months = stats.retention_by_month;
  return (
    <section className="stats-section">
      <h2>Retention</h2>
      <div className="stats-headline">
        <strong>{pct(retention.rate)}</strong>
        <span className="muted">
          of due entries remembered in {rangeWords}
          {retention.count ? ` (${num(retention.count)} tested)` : ''}
        </span>
      </div>
      <div className="stats-target" aria-hidden="true">
        <div className="track" />
        {retention.rate !== null && <div className="fill" style={{ width: pos(retention.rate) }} />}
        <div className="tick" style={{ left: pos(target) }} />
        <span style={{ left: 0 }}>70%</span>
        <span className="target" style={{ left: pos(target) }}>
          target {pct(target)}
        </span>
        <span style={{ right: 0 }}>100%</span>
      </div>
      <div className="stats-trio">
        <div>
          <strong>{pct(retention.young)}</strong>
          <span>young entries</span>
        </div>
        <div>
          <strong>{pct(retention.mature)}</strong>
          <span>mature entries</span>
        </div>
        <div>
          <strong>{pct(retention.predicted)}</strong>
          <span>predicted recall now</span>
        </div>
      </div>
      <p className="stats-note serif">{verdict}</p>
      <div
        className="stats-bars stats-months"
        role="img"
        aria-label={`Retention by month: ${months
          .map((m) => `${monthName(m.month)} ${pct(m.rate)}`)
          .join(', ')}`}
      >
        <div className="stats-target-line" style={{ bottom: `${monthHeight(target)}%` }} />
        {months.map((m) => (
          <div
            key={m.month}
            className={m.rate === null ? 'empty-bar' : ''}
            style={{ height: `${m.rate === null ? 2 : monthHeight(m.rate)}%` }}
            title={`${monthName(m.month)}: ${pct(m.rate)} of ${m.count}`}
          />
        ))}
      </div>
      <div className="stats-axis">
        <span>{monthName(months[0].month)}</span>
        <span>by month, dashed line is your target</span>
        <span>{monthName(months[months.length - 1].month)}</span>
      </div>
    </section>
  );
}

/** Bar height for a monthly rate: the chart starts at 50%. */
const monthHeight = (rate: number) => Math.max(2, ((rate - 0.5) / 0.5) * 100);
const monthName = (ym: string) => MONTHS[Number(ym.slice(5, 7)) - 1];

function Activity({ stats }: { stats: StatsDetails }) {
  const scroller = useRef<HTMLDivElement>(null);
  // Weeks run Monday to Sunday; pad the first one so rows line up.
  const { weeks, max, total, active } = useMemo(() => {
    const days = stats.activity;
    const first = new Date(`${days[0].date}T00:00:00`);
    const pad = (first.getDay() + 6) % 7;
    const cells: ({ date: string; count: number } | null)[] = [
      ...Array<null>(pad).fill(null),
      ...days,
    ];
    const weeks: { cells: typeof cells; label: string | null }[] = [];
    for (let i = 0; i < cells.length; i += 7) {
      const week = cells.slice(i, i + 7);
      // Label the week a month starts in.
      const start = week.find((d) => d && d.date.endsWith('-01'));
      weeks.push({
        cells: week,
        label: start ? MONTHS[Number(start.date.slice(5, 7)) - 1] : null,
      });
    }
    return {
      weeks,
      max: Math.max(1, ...days.map((d) => d.count)),
      total: days.reduce((n, d) => n + d.count, 0),
      active: days.filter((d) => d.count > 0).length,
    };
  }, [stats.activity]);

  // Most recent weeks first in view on narrow screens.
  useLayoutEffect(() => {
    const el = scroller.current;
    if (el) el.scrollLeft = el.scrollWidth;
  }, [weeks]);

  const level = (n: number) => (n === 0 ? 0 : Math.min(4, Math.ceil((n / max) * 4)));

  return (
    <section className="stats-section stats-wide">
      <h2>Activity</h2>
      <div className="stats-heatmap" ref={scroller}>
        <div className="stats-heatmap-months" aria-hidden="true">
          {weeks.map((w, i) => (
            <span key={i}>{w.label}</span>
          ))}
        </div>
        <div
          className="stats-heatmap-grid"
          role="img"
          aria-label={`${plural(total, 'review')} on ${plural(active, 'day')} in the last year`}
        >
          {weeks.map((w, i) => (
            <div key={i}>
              {w.cells.map((d, j) =>
                d ? (
                  <span
                    key={j}
                    className={`l${level(d.count)}`}
                    title={`${new Date(`${d.date}T00:00:00`).toLocaleDateString(undefined, {
                      day: 'numeric',
                      month: 'short',
                      year: 'numeric',
                    })}: ${plural(d.count, 'review')}`}
                  />
                ) : (
                  <span key={j} className="pad" />
                ),
              )}
            </div>
          ))}
        </div>
      </div>
      <div className="stats-axis">
        <span>
          {plural(total, 'review')} on {plural(active, 'day')} in the last year
        </span>
        <span className="stats-legend" aria-hidden="true">
          less <span className="l0" />
          <span className="l1" />
          <span className="l2" />
          <span className="l3" />
          <span className="l4" /> more
        </span>
      </div>
    </section>
  );
}

function Forecast({ forecast }: { forecast: number[] }) {
  const max = Math.max(1, ...forecast);
  const total = forecast.reduce((a, b) => a + b, 0);
  const label = (i: number) => (i === 0 ? 'Today' : i === 1 ? 'Tomorrow' : `In ${i} days`);
  return (
    <section className="stats-section">
      <h2>Coming up</h2>
      <div
        className="stats-bars"
        role="img"
        aria-label={`Due in the next ${forecast.length} days: ${forecast.join(', ')}`}
      >
        {forecast.map((n, i) => (
          <div
            key={i}
            className={i === 0 ? 'today' : ''}
            style={{ height: `${n ? Math.max(3, (n / max) * 100) : 0}%` }}
            title={`${label(i)}: ${n}`}
          />
        ))}
      </div>
      <div className="stats-axis">
        <span>Today</span>
        <span>+2 weeks</span>
        <span>+{forecast.length - 1} days</span>
      </div>
      <p className="stats-note">
        {forecast[0]
          ? `${plural(forecast[0], 'entry', 'entries')} due today (overdue included), `
          : ''}
        about <strong>{Math.round(total / forecast.length)} a day</strong> over the next{' '}
        {forecast.length} days. New entries come on top, as many as you choose.
      </p>
    </section>
  );
}

function Ratings({ ratings }: { ratings: [number, number, number, number] }) {
  const total = ratings.reduce((a, b) => a + b, 0);
  const names = ['Again', 'Hard', 'Good', 'Easy'];
  const share = (n: number) => (total ? n / total : 0);
  return (
    <>
      <div className="stats-stack" aria-hidden="true">
        {ratings.map((n, i) => (
          <span key={i} className={`r${i + 1}`} style={{ width: `${share(n) * 100}%` }} />
        ))}
      </div>
      <div className="stats-ratings">
        {ratings.map((n, i) => (
          <div key={i} className={i === 0 ? 'rating-again' : ''}>
            {names[i]}
            <span>
              {total ? pct(share(n)) : '–'} · {num(n)}
            </span>
          </div>
        ))}
      </div>
    </>
  );
}

function CardStates({ cards }: { cards: StatsDetails['cards'] }) {
  const rows = [
    { key: 'unseen', label: 'Unseen', note: 'never reviewed', n: cards.unseen },
    { key: 'learning', label: 'Learning', note: 'interval under a day', n: cards.learning },
    { key: 'young', label: 'Young', note: 'under 21 days', n: cards.young },
    { key: 'mature', label: 'Mature', note: '21 days or more', n: cards.mature },
    { key: 'suspended', label: 'Suspended', note: 'kept out of reviews', n: cards.suspended },
  ];
  return (
    <>
      <div className="stats-stack" aria-hidden="true">
        {rows.map((r) => (
          <span
            key={r.key}
            className={`s-${r.key}`}
            style={{ width: `${cards.total ? (r.n / cards.total) * 100 : 0}%` }}
          />
        ))}
      </div>
      <ul className="stats-states">
        {rows.map((r) => (
          <li key={r.key}>
            <span className={`swatch s-${r.key}`} aria-hidden="true" />
            <span className="stats-row-title">{r.label}</span>
            <span className="muted small">{r.note}</span>
            <span className="stats-figure">{num(r.n)}</span>
          </li>
        ))}
      </ul>
    </>
  );
}
