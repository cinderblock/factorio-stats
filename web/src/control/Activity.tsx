import { useState } from 'react';
import { Button } from 'react-aria-components';
import type { ActivityEntry, Control, RequestEntry } from './useControl.ts';

/** Compact JSON for a result or error, cut short. */
export function brief(value: unknown, max = 160): string {
  if (value === undefined || value === null) return '';
  const s = typeof value === 'string' ? value : JSON.stringify(value);
  return s.length > max ? `${s.slice(0, max - 1)}…` : s;
}

type Tone = 'good' | 'bad' | 'pending';

/** Where a request stands: its daemon refusal, the mod's ack, and its result. */
export function outcome(e: RequestEntry): { tone: Tone; label: string; detail?: string } {
  if (e.error) return { tone: 'bad', label: e.error.code, detail: e.error.message };
  if (!e.ack) return { tone: 'pending', label: 'sending' };
  const { status, code, error } = e.ack;
  if (status === 'rejected' || status === 'failed') {
    return { tone: 'bad', label: code ?? status, detail: brief(error) };
  }
  if (e.result) {
    return e.result.ok
      ? { tone: 'good', label: 'done', detail: brief(e.result.result) }
      : { tone: 'bad', label: 'failed', detail: brief(e.result.error) };
  }
  if (status === 'done') return { tone: 'good', label: 'done', detail: brief(e.ack.result) };
  return { tone: 'pending', label: status };
}

export function RequestSummary({ entry }: { entry: RequestEntry }) {
  const o = outcome(entry);
  return (
    <span className="outcome" role="status">
      <span className={`pill ${o.tone}`}>{o.label}</span>
      {o.detail && <code>{o.detail}</code>}
    </span>
  );
}

function clock(ms: number, utc: boolean): string {
  const d = new Date(ms);
  if (utc) return `${d.toISOString().slice(11, 19)}Z`;
  return d.toLocaleTimeString(undefined, {
    hour: 'numeric',
    minute: '2-digit',
    second: '2-digit',
    timeZoneName: 'short',
  });
}

export function Activity({ control }: { control: Control }) {
  const [utc, setUtc] = useState(false);
  return (
    <section className="panel activity" aria-labelledby="activity-title">
      <h2 id="activity-title">
        Activity <span className="muted">requests from this page and game events</span>
      </h2>
      {control.activity.length === 0 && <p className="muted">Nothing yet.</p>}
      <ol className="activity-list">
        {control.activity.map(e => (
          <li key={e.key}>
            <Button className="time" onPress={() => setUtc(u => !u)} aria-label={utc ? 'Show local time' : 'Show UTC'}>
              {clock(e.at, utc)}
            </Button>
            <Entry entry={e} />
          </li>
        ))}
      </ol>
    </section>
  );
}

function Entry({ entry }: { entry: ActivityEntry }) {
  if (entry.type === 'request') {
    return (
      <span className="entry">
        <strong>{entry.action}</strong>
        {entry.as_player && <span className="muted"> as {entry.as_player}</span>}
        {entry.args && Object.keys(entry.args).length > 0 && <code className="muted">{brief(entry.args, 80)}</code>}
        <RequestSummary entry={entry} />
      </span>
    );
  }
  return (
    <span className="entry">
      <span className={`pill ${entry.ok === false ? 'bad' : 'event'}`}>
        {entry.ok === undefined ? 'event' : 'result'}
      </span>
      <strong>{entry.topic}</strong>
      {entry.data !== undefined && <code>{brief(entry.data)}</code>}
    </span>
  );
}
