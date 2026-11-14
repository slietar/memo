import { useEffect, useState } from 'react';
import { api, type Me } from '../api';
import { currentSubscription, disablePush, enablePush, pushSupport, timeZone } from '../push';

const toTime = (minutes: number) =>
  `${String(Math.floor(minutes / 60)).padStart(2, '0')}:${String(minutes % 60).padStart(2, '0')}`;
const fromTime = (value: string) => {
  const [h, m] = value.split(':').map(Number);
  return h * 60 + m;
};

export function Notifications({ me, online }: { me: Me; online: boolean }) {
  const support = pushSupport();
  const [subscribed, setSubscribed] = useState<boolean | null>(null);
  const [threshold, setThreshold] = useState(me.notify_threshold);
  const [includeNew, setIncludeNew] = useState(me.notify_include_new);
  const [quiet, setQuiet] = useState(me.quiet_start !== me.quiet_end);
  const [quietStart, setQuietStart] = useState(
    me.quiet_start === me.quiet_end ? 1320 : me.quiet_start,
  );
  const [quietEnd, setQuietEnd] = useState(me.quiet_start === me.quiet_end ? 480 : me.quiet_end);
  const [busy, setBusy] = useState(false);
  const [message, setMessage] = useState<string | null>(null);

  useEffect(() => {
    void currentSubscription().then((s) => setSubscribed(s !== null));
  }, []);

  async function run(action: () => Promise<string | null>) {
    setBusy(true);
    setMessage(null);
    try {
      setMessage(await action());
    } catch (err) {
      setMessage((err as Error).message);
    } finally {
      setSubscribed((await currentSubscription()) !== null);
      setBusy(false);
    }
  }

  const toggleDevice = () =>
    run(async () => {
      if (subscribed) {
        await disablePush();
        return 'Notifications turned off on this device.';
      }
      await enablePush();
      return 'Notifications are on for this device.';
    });

  const save = () =>
    run(async () => {
      await api.updateMe({
        notify_threshold: threshold,
        notify_include_new: includeNew,
        quiet_start: quiet ? quietStart : 0,
        quiet_end: quiet ? quietEnd : 0,
        timezone: timeZone(),
      });
      return 'Saved.';
    });

  const test = () =>
    run(async () => {
      const r = await api.pushTest();
      if (r.sent === 0 && r.failed.length === 0) return 'No device is subscribed.';
      return (
        `Sent to ${r.sent} device${r.sent === 1 ? '' : 's'}.` +
        (r.failed.length ? ` ${r.failed.length} failed: ${r.failed[0]}` : '') +
        (r.removed ? ` Removed ${r.removed} expired subscription(s).` : '')
      );
    });

  return (
    <section>
      <h2>Notifications</h2>
      <p className="muted small">
        Memo pings you once enough cards are due, then stays quiet until you've worked the backlog
        down. Cards you pressed Again on count as soon as they're back.
      </p>

      {support === 'needs-install' && (
        <p className="small">
          On iPhone and iPad, notifications need Memo on the Home Screen (iOS 16.4 or later): tap
          Share, then <strong>Add to Home Screen</strong>, and open Memo from there.
        </p>
      )}
      {support === 'unsupported' && (
        <p className="small">This browser can't receive push notifications.</p>
      )}
      {support === 'supported' && (
        <div className="row">
          <button
            className={subscribed ? '' : 'primary'}
            disabled={busy || subscribed === null || !online}
            onClick={() => void toggleDevice()}
          >
            {subscribed ? 'Turn off on this device' : 'Turn on for this device'}
          </button>
          {subscribed && (
            <button disabled={busy || !online} onClick={() => void test()}>
              Send a test
            </button>
          )}
        </div>
      )}

      <div style={{ marginTop: '1rem' }}>
        <label>
          Notify when at least this many cards are due
          <input
            type="number"
            min={1}
            max={10000}
            value={threshold}
            onChange={(e) => setThreshold(Math.max(1, Number(e.target.value)))}
          />
        </label>
        <label className="check">
          <input
            type="checkbox"
            checked={includeNew}
            onChange={(e) => setIncludeNew(e.target.checked)}
          />
          <span>
            Count new cards too
            <span className="muted small">
              {' '}
              (today's remaining new cards; off means only reviews of cards you've seen count, so
              unseen cards alone never trigger a ping)
            </span>
          </span>
        </label>
        <label className="check">
          <input type="checkbox" checked={quiet} onChange={(e) => setQuiet(e.target.checked)} />
          <span>Quiet hours</span>
        </label>
        {quiet && (
          <div className="row">
            <input
              type="time"
              aria-label="Quiet from"
              value={toTime(quietStart)}
              onChange={(e) => e.target.value && setQuietStart(fromTime(e.target.value))}
            />
            <span className="muted">to</span>
            <input
              type="time"
              aria-label="Quiet until"
              value={toTime(quietEnd)}
              onChange={(e) => e.target.value && setQuietEnd(fromTime(e.target.value))}
            />
          </div>
        )}
        <p className="muted small">Times are in {timeZone()}.</p>
        <button disabled={busy || !online} onClick={() => void save()}>
          Save
        </button>
      </div>
      {message && <p className="message">{message}</p>}
    </section>
  );
}
