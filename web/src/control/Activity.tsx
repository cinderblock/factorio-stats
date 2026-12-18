import { useState } from 'react';
import { PulseIcon, TimeButton, ZoneToggle } from '../components/ui.tsx';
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

/** Plain next-step guidance for common daemon and mod refusal codes. */
function nextStep(code: string): string | undefined {
  switch (code) {
    case 'disabled_in_game':
      return 'An in-game admin must enable this map setting before it can run.';
    case 'lockdown':
      return 'Run /fctl lockdown off in game to allow actions again.';
    case 'rate_limited':
      return 'Wait a few seconds, then try again.';
    case 'not_linked':
      return 'Run fctl.link_offer, then have the player claim the code in game.';
    case 'game_paused':
      return 'The server is paused. Unpause or join the game, then try again.';
    case 'link_unavailable':
      return 'Check that RCON is reachable from the daemon.';
    default:
      return undefined;
  }
}

export function RequestSummary({ entry, showHint = false }: { entry: RequestEntry; showHint?: boolean }) {
  const o = outcome(entry);
  const hint = showHint && o.tone === 'bad' ? nextStep(o.label) : undefined;
  return (
    <span className="outcome" role="status" aria-live="polite">
      <span className={`pill ${o.tone}`}>{o.label}</span>
      {o.detail && <code>{o.detail}</code>}
      {hint && <span className="outcome-hint">{hint}</span>}
    </span>
  );
}

export function Activity({ control }: { control: Control }) {
  const [utc, setUtc] = useState(false);
  const nowMs = Date.now();

  return (
    <section className="panel activity" aria-labelledby="activity-title">
      <div className="panel-head wrap">
        <div>
          <h2 id="activity-title">
            <PulseIcon />
            <span>Activity</span>
          </h2>
          <p className="panel-sub">Requests from this page and live game events</p>
        </div>
        <ZoneToggle utc={utc} onChange={setUtc} />
      </div>
      {control.activity.length === 0 ? (
        <div className="empty-state">
          <p className="muted">No requests or events yet. Run an action to see live results here.</p>
        </div>
      ) : (
        <ol className="activity-list">
          {control.activity.map(e => (
            <li key={e.key} className="activity-item">
              <TimeButton ms={e.at} utc={utc} onToggleUtc={() => setUtc(u => !u)} nowMs={nowMs} />
              <Entry entry={e} />
            </li>
          ))}
        </ol>
      )}
    </section>
  );
}

function Entry({ entry }: { entry: ActivityEntry }) {
  if (entry.type === 'request') {
    return (
      <span className="entry">
        <strong className="mono">{entry.action}</strong>
        {entry.as_player && <span className="tag">as {entry.as_player}</span>}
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
      <strong className="mono">{entry.topic}</strong>
      {entry.data !== undefined && <code>{brief(entry.data)}</code>}
    </span>
  );
}
