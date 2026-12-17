import { useState } from 'react';
import { Button } from 'react-aria-components';
import { atLeast, type Channel, type Role, type SignalCount } from './api.ts';
import type { SignalValue } from './args.ts';
import { NumberInput, SignalInputs } from './fields.tsx';
import { RequestSummary } from './Activity.tsx';
import type { Control, RequestEntry } from './useControl.ts';

const INT32_MIN = -2147483648;
const INT32_MAX = 2147483647;

export function signalLabel(s: SignalCount['signal']): string {
  const quality = s.quality && s.quality !== 'normal' ? ` (${s.quality})` : '';
  return `${s.name}${quality}`;
}

export function Channels({ control }: { control: Control }) {
  const { channels, status } = control;
  if (!channels || !status) return null;
  return (
    <section className="panel" aria-labelledby="channels-title">
      <h2 id="channels-title">
        Channels <span className="muted">web combinators, by channel</span>
      </h2>
      {channels.length === 0 && (
        <p className="muted">
          No channels yet. Place a web combinator in game and give it a channel name; channels whose read role is above
          yours are hidden.
        </p>
      )}
      {channels.map(ch => (
        <ChannelCard key={ch.name} channel={ch} control={control} role={status.principal.role} />
      ))}
    </section>
  );
}

function SignalList({ signals, empty }: { signals: SignalCount[]; empty: string }) {
  if (signals.length === 0) return <p className="muted small">{empty}</p>;
  return (
    <table className="signals">
      <tbody>
        {[...signals]
          .sort((a, b) => a.signal.name.localeCompare(b.signal.name))
          .map(s => (
            <tr key={`${s.signal.type ?? 'item'}/${s.signal.name}/${s.signal.quality ?? 'normal'}`}>
              <td className="muted small">{s.signal.type ?? 'item'}</td>
              <td>{signalLabel(s.signal)}</td>
              <td className="num">{s.count.toLocaleString()}</td>
            </tr>
          ))}
      </tbody>
    </table>
  );
}

function ChannelCard({ channel, control, role }: { channel: Channel; control: Control; role: Role }) {
  const canWrite = atLeast(role, channel.write_role);
  const [editing, setEditing] = useState(false);
  return (
    <div className="channel">
      <h3>
        {channel.name}{' '}
        <span className="muted small">
          read {channel.read_role} · write {channel.write_role}
        </span>
      </h3>
      <div className="channel-cols">
        <div>
          <h4>From the game</h4>
          <SignalList signals={channel.inputs} empty="No input signals." />
        </div>
        <div>
          <h4>To the game</h4>
          {editing ? (
            <OutputsEditor channel={channel} control={control} onDone={() => setEditing(false)} />
          ) : (
            <>
              <SignalList signals={channel.outputs} empty="No output signals." />
              {canWrite && (
                <Button className="button" onPress={() => setEditing(true)}>
                  Edit outputs
                </Button>
              )}
            </>
          )}
        </div>
      </div>
    </div>
  );
}

interface Row extends SignalValue {
  key: number;
  count: number;
}

let nextKey = 0;
const row = (s?: SignalCount): Row => ({
  key: nextKey++,
  type: s?.signal.type ?? 'item',
  name: s?.signal.name ?? '',
  quality: s?.signal.quality ?? '',
  count: s?.count ?? 1,
});

function OutputsEditor({ channel, control, onDone }: { channel: Channel; control: Control; onDone: () => void }) {
  const [rows, setRows] = useState<Row[]>(() => channel.outputs.map(row));
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const [last, setLast] = useState<RequestEntry>();

  const change = (key: number, patch: Partial<Row>) =>
    setRows(rs => rs.map(r => (r.key === key ? { ...r, ...patch } : r)));

  const save = async () => {
    const filled = rows.filter(r => r.name.trim());
    if (filled.some(r => !Number.isInteger(r.count) || r.count < INT32_MIN || r.count > INT32_MAX)) {
      setError('Counts must be whole numbers that fit in 32 bits.');
      return;
    }
    setError(undefined);
    setBusy(true);
    try {
      const signals = filled.map(r => ({
        signal: { type: r.type, name: r.name.trim(), ...(r.quality.trim() ? { quality: r.quality.trim() } : {}) },
        count: r.count,
      }));
      const entry = await control.setOutputs(channel.name, signals);
      setLast(entry);
      if (!entry.error && entry.ack && (entry.ack.status === 'done' || entry.ack.status === 'queued')) onDone();
    } finally {
      setBusy(false);
    }
  };

  return (
    <form
      className="outputs-editor"
      onSubmit={e => {
        e.preventDefault();
        void save();
      }}
    >
      {rows.map(r => (
        <fieldset key={r.key} className="signal-row">
          <legend className="sr-only">Signal</legend>
          <SignalInputs value={r} onChange={v => change(r.key, v)} />
          <NumberInput
            label="Count"
            integer
            min={INT32_MIN}
            max={INT32_MAX}
            value={r.count}
            onChange={count => change(r.key, { count })}
          />
          <Button
            className="button"
            aria-label={`Remove ${r.name || 'signal'}`}
            onPress={() => setRows(rs => rs.filter(x => x.key !== r.key))}
          >
            Remove
          </Button>
        </fieldset>
      ))}
      {error && <p className="field-error">{error}</p>}
      <div className="row">
        <Button className="button" onPress={() => setRows(rs => [...rs, row()])}>
          Add signal
        </Button>
        <Button type="submit" className="button primary" isDisabled={busy}>
          {busy ? 'Saving…' : 'Save outputs'}
        </Button>
        <Button className="button" onPress={onDone}>
          Cancel
        </Button>
        {last && <RequestSummary entry={(control.activity.find(e => e.key === last.key) as RequestEntry) ?? last} />}
      </div>
    </form>
  );
}
