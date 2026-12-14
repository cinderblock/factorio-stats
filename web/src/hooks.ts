import { useEffect, useRef, useState } from 'react';
import { api, subscribe, type Kind, type Point, type World } from './api.ts';
import { chunks, fillGaps, merge, perMinute, TIER_TICKS, tierFor } from './history.ts';
import type { Tier } from './api.ts';

export type Async<T> = { data: T | undefined; error: Error | undefined; loading: boolean };

/** Run `load` whenever `key` changes; keeps the previous data while reloading. */
export function useAsync<T>(load: () => Promise<T>, key: string): Async<T> {
  const [state, setState] = useState<Async<T>>({ data: undefined, error: undefined, loading: true });
  const loadRef = useRef(load);
  loadRef.current = load;
  useEffect(() => {
    let cancelled = false;
    setState(s => ({ ...s, loading: true }));
    loadRef.current().then(
      data => !cancelled && setState({ data, error: undefined, loading: false }),
      (error: Error) => !cancelled && setState(s => ({ data: s.data, error, loading: false })),
    );
    return () => {
      cancelled = true;
    };
  }, [key]);
  return state;
}

/** The selected world, kept current over the live stream. */
export function useWorld(id: string | undefined): { world: World | undefined; connected: boolean } {
  const [world, setWorld] = useState<World>();
  const [connected, setConnected] = useState(false);
  useEffect(() => {
    if (!id) return;
    setWorld(undefined);
    const close = subscribe(
      id,
      w => {
        setConnected(true);
        setWorld(w);
      },
      () => setConnected(false),
    );
    return close;
  }, [id]);
  return { world, connected };
}

/** Wall clock that ticks every `ms`, for "x ago" labels. */
export function useNow(ms = 1000): number {
  const [now, setNow] = useState(Date.now());
  useEffect(() => {
    const t = setInterval(() => setNow(Date.now()), ms);
    return () => clearInterval(t);
  }, [ms]);
  return now;
}

export interface SeriesSelection {
  kind: Kind;
  name: string;
  quality?: string;
  surface?: string;
}

/** Settled chunks never change for a data version; keep them in memory as well as the HTTP cache. */
const settledCache = new Map<string, Promise<Point[]>>();

/** Per-minute rates for the last `span` ticks of game time, refreshed as the game advances. */
export function useSeries(
  world: World,
  selection: SeriesSelection | undefined,
  span: number,
): Async<{ tier: Tier; points: Point[] }> {
  const tier = tierFor(span);
  const to = world.last_tick;
  const from = Math.max(0, to - span);
  const settled = Math.max(0, world.last_tick - (world.session?.interval ?? 3600));
  // Refetch once per bucket of game time, not on every update.
  const edge = Math.floor(to / TIER_TICKS[tier]);
  const key = selection
    ? [
        world.id,
        world.data_version,
        selection.kind,
        selection.name,
        selection.quality,
        selection.surface,
        span,
        edge,
      ].join('|')
    : '';
  return useAsync(async () => {
    if (!selection) return { tier, points: [] };
    // One-second buckets are only the live edge, never settled: one request, no caching.
    if (tier === '1s') {
      const { points } = await api.series(world.id, { ...selection, res: tier, from, to });
      return { tier, points: perMinute(fillGaps(points, tier, to - TIER_TICKS[tier]), tier) };
    }
    const parts = await Promise.all(
      chunks(from, to, tier, settled).map(c => {
        const params = { ...selection, res: tier, from: c.from, to: c.to };
        if (!c.settled) return api.series(world.id, params).then(r => r.points);
        const cacheKey = JSON.stringify([world.id, world.data_version, params]);
        let p = settledCache.get(cacheKey);
        if (!p) {
          p = api.series(world.id, { ...params, v: world.data_version }).then(r => r.points);
          p.catch(() => settledCache.delete(cacheKey));
          settledCache.set(cacheKey, p);
        }
        return p;
      }),
    );
    return { tier, points: perMinute(fillGaps(merge(parts, from, to), tier, to - TIER_TICKS[tier]), tier) };
  }, key);
}
