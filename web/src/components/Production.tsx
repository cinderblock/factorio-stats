import { useMemo, useState } from 'react';
import { api, type Kind, type Rate, type RateWindow, type World } from '../api.ts';
import { amount, duration, prettyName, TICKS_PER_DAY, TICKS_PER_HOUR, TICKS_PER_MINUTE } from '../format.ts';
import { useAsync, useSeries, type SeriesSelection } from '../hooks.ts';
import { SeriesChart } from './SeriesChart.tsx';

const KINDS: { kind: Kind; label: string }[] = [
  { kind: 'item', label: 'Items' },
  { kind: 'fluid', label: 'Fluids' },
  { kind: 'build', label: 'Buildings' },
  { kind: 'kill', label: 'Kills' },
  { kind: 'pollution', label: 'Pollution' },
];

const WINDOWS: RateWindow[] = ['5s', '1m', '10m', '1h', '10h', '50h'];
/** Windows served from one-second buckets, which change every second rather than every minute. */
const FINE_WINDOWS: RateWindow[] = ['5s', '1m'];

const RANGES: { label: string; ticks: number }[] = [
  { label: '10m', ticks: 10 * TICKS_PER_MINUTE },
  { label: '1h', ticks: TICKS_PER_HOUR },
  { label: '6h', ticks: 6 * TICKS_PER_HOUR },
  { label: '1d', ticks: TICKS_PER_DAY },
  { label: '1w', ticks: 7 * TICKS_PER_DAY },
  { label: '30d', ticks: 30 * TICKS_PER_DAY },
  { label: 'All', ticks: Number.MAX_SAFE_INTEGER },
];

function Segmented<T extends string>({
  value,
  options,
  onChange,
}: {
  value: T;
  options: { value: T; label: string }[];
  onChange: (v: T) => void;
}) {
  return (
    <div className="segmented" role="group">
      {options.map(o => (
        <button key={o.value} className={o.value === value ? 'active' : ''} onClick={() => onChange(o.value)}>
          {o.label}
        </button>
      ))}
    </div>
  );
}

function sameSeries(a: SeriesSelection | undefined, r: Rate, kind: Kind) {
  return a?.kind === kind && a.name === r.name && a.quality === r.quality;
}

export function Production({ world }: { world: World }) {
  const [kind, setKind] = useState<Kind>('item');
  const [window, setWindow] = useState<RateWindow>('10m');
  const [surface, setSurface] = useState<string>('');
  const [selected, setSelected] = useState<SeriesSelection>();
  const [range, setRange] = useState(RANGES[2]!.ticks);

  // Rates change at most once per collection cycle, and stored windows only once per minute bucket.
  const interval = world.session?.interval ?? TICKS_PER_MINUTE;
  const cycle = Math.floor(world.last_tick / (FINE_WINDOWS.includes(window) ? interval : TICKS_PER_MINUTE));
  const rates = useAsync(
    () => api.rates(world.id, { kind, window, surface: surface || undefined, limit: 40 }),
    [world.id, world.data_version, kind, window, surface, cycle].join('|'),
  );

  const selection = selected && { ...selected, surface: surface || undefined };
  const span = Math.min(range, Math.max(world.last_tick, 10 * TICKS_PER_MINUTE));
  const series = useSeries(world, selection, span);

  const surfaces = useMemo(
    () => world.surfaces.map(s => ({ value: s.name, label: s.platform ?? prettyName(s.planet ?? s.name) })),
    [world.surfaces],
  );

  const max = Math.max(1, ...(rates.data ?? []).map(r => Math.max(r.input, r.output)));

  return (
    <section className="panel production">
      <div className="toolbar">
        <h2>Production</h2>
        <Segmented value={kind} options={KINDS.map(k => ({ value: k.kind, label: k.label }))} onChange={setKind} />
        <Segmented value={window} options={WINDOWS.map(w => ({ value: w, label: w }))} onChange={setWindow} />
        <select value={surface} onChange={e => setSurface(e.target.value)} aria-label="Surface">
          <option value="">All surfaces</option>
          {surfaces.map(s => (
            <option key={s.value} value={s.value}>
              {s.label}
            </option>
          ))}
        </select>
      </div>

      {selection && (
        <div className="detail">
          <div className="toolbar">
            <h3>
              {prettyName(selection.name)}
              {selection.quality && selection.quality !== 'normal' && <span className="tag">{selection.quality}</span>}
            </h3>
            <Segmented
              value={String(range)}
              options={RANGES.map(r => ({ value: String(r.ticks), label: r.label }))}
              onChange={v => setRange(Number(v))}
            />
            <span className="muted small">
              {series.data && `per minute, ${series.data.tier} buckets over ${duration(span)}`}
            </span>
            <button className="link" onClick={() => setSelected(undefined)}>
              close
            </button>
          </div>
          {series.error ? (
            <p className="error">{series.error.message}</p>
          ) : (
            <SeriesChart points={series.data?.points ?? []} />
          )}
        </div>
      )}

      {rates.error && <p className="error">{rates.error.message}</p>}
      {rates.data && rates.data.length === 0 && <p className="muted">Nothing recorded in this window.</p>}
      {rates.data && rates.data.length > 0 && (
        <table className="grid rates">
          <thead>
            <tr>
              <th>{KINDS.find(k => k.kind === kind)?.label}</th>
              <th className="num">Produced /min</th>
              <th className="num">Consumed /min</th>
              <th className="num">Net</th>
              <th className="bars" />
            </tr>
          </thead>
          <tbody>
            {rates.data.map(r => {
              const net = r.input - r.output;
              return (
                <tr
                  key={`${r.surface}-${r.name}-${r.quality}`}
                  className={sameSeries(selected, r, kind) ? 'selected' : ''}
                  onClick={() => setSelected({ kind, name: r.name, quality: r.quality })}
                >
                  <td>
                    {prettyName(r.name)}
                    {r.quality !== 'normal' && <span className="tag">{r.quality}</span>}
                  </td>
                  <td className="num">{amount(r.input)}</td>
                  <td className="num">{amount(r.output)}</td>
                  <td className={`num ${net < 0 ? 'neg' : ''}`}>{amount(net)}</td>
                  <td className="bars">
                    <div className="hbar in" style={{ width: `${(r.input / max) * 100}%` }} />
                    <div className="hbar out" style={{ width: `${(r.output / max) * 100}%` }} />
                  </td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </section>
  );
}
