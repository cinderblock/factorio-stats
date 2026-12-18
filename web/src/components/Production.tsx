import { useMemo, useState } from 'react';
import { Button, Input, SearchField } from 'react-aria-components';
import { api, type Kind, type Rate, type RateWindow, type World } from '../api.ts';
import { amount, duration, prettyName, TICKS_PER_DAY, TICKS_PER_HOUR } from '../format.ts';
import { useAsync, useSeries, type SeriesSelection } from '../hooks.ts';
import { SeriesChart } from './SeriesChart.tsx';
import { ChartIcon, CloseIcon, OptionPicker, SearchIcon, Segmented } from './ui.tsx';

const KINDS: { kind: Kind; label: string }[] = [
  { kind: 'item', label: 'Items' },
  { kind: 'fluid', label: 'Fluids' },
  { kind: 'build', label: 'Buildings' },
  { kind: 'kill', label: 'Kills' },
  { kind: 'pollution', label: 'Pollution' },
];

const WINDOWS: RateWindow[] = ['10m', '1h', '10h', '50h'];

const RANGES: { label: string; ticks: number }[] = [
  { label: '1h', ticks: TICKS_PER_HOUR },
  { label: '6h', ticks: 6 * TICKS_PER_HOUR },
  { label: '1d', ticks: TICKS_PER_DAY },
  { label: '1w', ticks: 7 * TICKS_PER_DAY },
  { label: '30d', ticks: 30 * TICKS_PER_DAY },
  { label: 'All', ticks: Number.MAX_SAFE_INTEGER },
];

function sameSeries(a: SeriesSelection | undefined, r: Rate, kind: Kind) {
  return a?.kind === kind && a.name === r.name && a.quality === r.quality;
}

export function Production({ world }: { world: World }) {
  const [kind, setKind] = useState<Kind>('item');
  const [window, setWindow] = useState<RateWindow>('10m');
  const [surface, setSurface] = useState<string>('');
  const [query, setQuery] = useState('');
  const [selected, setSelected] = useState<SeriesSelection>();
  const [range, setRange] = useState(RANGES[1]!.ticks);

  // Rates change at most once per collection cycle.
  const cycle = Math.floor(world.last_tick / (world.session?.interval ?? 3600));
  const rates = useAsync(
    () => api.rates(world.id, { kind, window, surface: surface || undefined, limit: 40 }),
    [world.id, world.data_version, kind, window, surface, cycle].join('|'),
  );

  const selection = selected && { ...selected, surface: surface || undefined };
  const span = Math.min(range, Math.max(world.last_tick, TICKS_PER_HOUR));
  const series = useSeries(world, selection, span);

  const surfaceOptions = useMemo(
    () => [
      { value: '', label: 'All surfaces' },
      ...world.surfaces.map(s => ({ value: s.name, label: s.platform ?? prettyName(s.planet ?? s.name) })),
    ],
    [world.surfaces],
  );

  const filteredRates = useMemo(() => {
    const list = rates.data ?? [];
    const q = query.trim().toLowerCase();
    if (!q) return list;
    return list.filter(
      r => r.name.toLowerCase().includes(q) || prettyName(r.name).toLowerCase().includes(q) || r.quality.includes(q),
    );
  }, [rates.data, query]);

  const max = Math.max(1, ...filteredRates.map(r => Math.max(r.input, r.output)));
  const selectedRate = selected ? (rates.data ?? []).find(r => sameSeries(selected, r, kind)) : undefined;

  return (
    <section className="panel production" aria-labelledby="production-heading">
      <div className="panel-head wrap">
        <h2 id="production-heading">
          <ChartIcon />
          <span>Production</span>
        </h2>
        <div className="legend-inline" aria-hidden="true">
          <span className="legend-item">
            <span className="swatch in" />
            Produced
          </span>
          <span className="legend-item">
            <span className="swatch out" />
            Consumed
          </span>
        </div>
      </div>

      <div className="toolbar">
        <Segmented
          label="Statistic category"
          value={kind}
          options={KINDS.map(k => ({ value: k.kind, label: k.label }))}
          onChange={setKind}
        />
        <Segmented
          label="Rate window"
          value={window}
          options={WINDOWS.map(w => ({ value: w, label: w }))}
          onChange={setWindow}
        />
        <OptionPicker label="Surface" value={surface} options={surfaceOptions} onChange={setSurface} />
        {(rates.data?.length ?? 0) > 6 && (
          <SearchField className="inline-search" aria-label="Filter items" value={query} onChange={setQuery}>
            <SearchIcon />
            <Input placeholder="Filter…" />
            {query && (
              <Button className="icon-clear" aria-label="Clear filter" onPress={() => setQuery('')}>
                <CloseIcon />
              </Button>
            )}
          </SearchField>
        )}
      </div>

      {selection && (
        <div className="detail">
          <div className="detail-head">
            <div className="detail-title">
              <h3>
                {prettyName(selection.name)}
                {selection.quality && selection.quality !== 'normal' && (
                  <span className="tag">{selection.quality}</span>
                )}
              </h3>
              {selectedRate && (
                <div className="detail-kpis mono">
                  <span className="kpi-in">+{amount(selectedRate.input)}/m</span>
                  <span className="kpi-out">−{amount(selectedRate.output)}/m</span>
                  <span className={selectedRate.input - selectedRate.output < 0 ? 'neg' : 'pos'}>
                    net {amount(selectedRate.input - selectedRate.output)}/m
                  </span>
                </div>
              )}
            </div>
            <div className="detail-controls">
              <Segmented
                label="Chart time range"
                compact
                value={String(range)}
                options={RANGES.map(r => ({ value: String(r.ticks), label: r.label }))}
                onChange={v => setRange(Number(v))}
              />
              <span className="muted small mono">
                {series.data && `${series.data.tier} buckets · ${duration(span)}`}
              </span>
              <Button className="button subtle icon-text" onPress={() => setSelected(undefined)}>
                <CloseIcon />
                <span>Close</span>
              </Button>
            </div>
          </div>
          {series.error ? (
            <p className="field-error">
              Could not load chart history ({series.error.message}). Try another range or reload the page.
            </p>
          ) : (
            <SeriesChart points={series.data?.points ?? []} />
          )}
        </div>
      )}

      {rates.error && (
        <p className="field-error">
          Could not load production rates ({rates.error.message}). Check that the daemon is reachable and refresh.
        </p>
      )}
      {rates.data && rates.data.length === 0 && (
        <p className="muted">Nothing recorded in this window. Try a longer window or select another category.</p>
      )}
      {rates.data && rates.data.length > 0 && filteredRates.length === 0 && (
        <p className="muted">
          No entries match "{query}". Clear the filter to see all {rates.data.length} rows.
        </p>
      )}
      {filteredRates.length > 0 && (
        <div className="table-wrap">
          <table className="grid rates">
            <thead>
              <tr>
                <th>{KINDS.find(k => k.kind === kind)?.label}</th>
                <th className="num">Produced /min</th>
                <th className="num">Consumed /min</th>
                <th className="num">Net</th>
                <th className="bars" aria-label="Relative rate comparison" />
              </tr>
            </thead>
            <tbody>
              {filteredRates.map(r => {
                const net = r.input - r.output;
                const isSelected = sameSeries(selected, r, kind);
                const pick = () => setSelected({ kind, name: r.name, quality: r.quality });
                return (
                  <tr
                    key={`${r.surface}-${r.name}-${r.quality}`}
                    className={isSelected ? 'selected' : ''}
                    onClick={pick}
                  >
                    <td>
                      <Button className="row-select-btn" onPress={pick}>
                        <span>{prettyName(r.name)}</span>
                        {r.quality !== 'normal' && <span className="tag">{r.quality}</span>}
                      </Button>
                    </td>
                    <td className="num mono">{amount(r.input)}</td>
                    <td className="num mono">{amount(r.output)}</td>
                    <td className={`num mono ${net < 0 ? 'neg' : net > 0 ? 'pos' : ''}`}>
                      {net > 0 ? `+${amount(net)}` : amount(net)}
                    </td>
                    <td className="bars">
                      <div className="hbar-track">
                        <div className="hbar in" style={{ width: `${(r.input / max) * 100}%` }} />
                      </div>
                      <div className="hbar-track">
                        <div className="hbar out" style={{ width: `${(r.output / max) * 100}%` }} />
                      </div>
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}
