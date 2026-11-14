import { useEffect, useState } from 'react';
import { api, type Me } from '../api';
import { deviceStatus, disablePush, enablePush, timeZone, type DeviceState } from '../push';

const toTime = (minutes: number) =>
  `${String(Math.floor(minutes / 60)).padStart(2, '0')}:${String(minutes % 60).padStart(2, '0')}`;
const fromTime = (value: string) => {
  const [h, m] = value.split(':').map(Number);
  return h * 60 + m;
};

const STATUS: Record<DeviceState, { label: string; tone: 'on' | 'off' | 'warn' }> = {
  on: { label: 'On for this device', tone: 'on' },
  off: { label: 'Off on this device', tone: 'off' },
  blocked: { label: 'Blocked on this device', tone: 'warn' },
  'needs-install': { label: 'Needs the Home Screen app', tone: 'warn' },
  unsupported: { label: 'Not available in this browser', tone: 'warn' },
};

export function Notifications({
  me,
  online,
  onMeChange,
}: {
  me: Me;
  online: boolean;
  onMeChange: (me: Me) => void;
}) {
  const [device, setDevice] = useState<{ state: DeviceState; devices: number | null } | null>(null);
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
    void deviceStatus().then(setDevice);
  }, []);

  async function run(action: () => Promise<string | null>) {
    setBusy(true);
    setMessage(null);
    try {
      setMessage(await action());
    } catch (err) {
      setMessage((err as Error).message);
    } finally {
      setDevice(await deviceStatus());
      // Turning a device on also saves the time zone; keep the app's copy fresh.
      await api.me().then(onMeChange, () => {});
      setBusy(false);
    }
  }

  const toggleDevice = () =>
    run(async () => {
      if (device?.state === 'on') {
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

      <div className={`push-status ${device ? STATUS[device.state].tone : 'off'}`} role="status">
        <span className="dot" aria-hidden="true" />
        <div>
          <strong>{device ? STATUS[device.state].label : 'Checking…'}</strong>
          {device?.state === 'on' && (
            <div className="small">
              You'll get a notification when {threshold} or more cards are due.
            </div>
          )}
          {device?.state === 'off' && (
            <div className="small">This device won't get notifications.</div>
          )}
          {device?.state === 'blocked' && (
            <div className="small">
              Notifications were declined for Memo. Allow them in the system settings (on iPhone:
              Settings → Notifications → Memo), then come back here.
            </div>
          )}
          {device?.state === 'needs-install' && (
            <div className="small">
              On iPhone and iPad, notifications need Memo on the Home Screen (iOS 16.4 or later):
              tap Share, then <strong>Add to Home Screen</strong>, and open Memo from there.
            </div>
          )}
          {device?.state === 'unsupported' && (
            <div className="small">This browser can't receive push notifications.</div>
          )}
          {device?.devices != null && device.devices > 0 && (
            <div className="small muted">
              {device.devices === 1
                ? '1 device on your account gets notifications.'
                : `${device.devices} devices on your account get notifications.`}
            </div>
          )}
        </div>
      </div>

      {(device?.state === 'on' || device?.state === 'off') && (
        <div className="row">
          <button
            className={device.state === 'on' ? '' : 'primary'}
            disabled={busy || !online}
            onClick={() => void toggleDevice()}
          >
            {device.state === 'on' ? 'Turn off on this device' : 'Turn on for this device'}
          </button>
          {device.state === 'on' && (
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
