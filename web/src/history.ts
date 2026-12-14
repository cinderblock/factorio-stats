// Loading a series over a time range. Settled history (before the world's last tick minus one collection
// interval) is fetched in fixed, aligned chunks tagged with the data version, which the daemon marks
// immutable, so the browser cache keeps it indefinitely. Only the live edge is refetched as the game runs.

import type { Point, Tier } from './api.ts';
import { TICKS_PER_DAY, TICKS_PER_HOUR, TICKS_PER_MINUTE, TICKS_PER_SECOND } from './format.ts';

export const TIER_TICKS: Record<Tier, number> = {
  '1s': TICKS_PER_SECOND,
  '1m': TICKS_PER_MINUTE,
  '10m': 10 * TICKS_PER_MINUTE,
  '1h': TICKS_PER_HOUR,
};

/** Buckets per cacheable chunk. */
export const CHUNK_BUCKETS = 1440;

/** How far back the daemon keeps one-second buckets. */
export const FINE_TICKS = 10 * TICKS_PER_MINUTE;

/** The resolution to show a span of game time at: about 360 to 1500 points. Matches daemon retention. */
export function tierFor(spanTicks: number): Tier {
  if (spanTicks <= FINE_TICKS) return '1s';
  if (spanTicks <= 1 * TICKS_PER_DAY) return '1m';
  if (spanTicks <= 10 * TICKS_PER_DAY) return '10m';
  return '1h';
}

export interface Chunk {
  from: number;
  to: number;
  /** Whether every bucket in it is settled, so it can be requested as immutable. */
  settled: boolean;
}

/**
 * Split [from, to] into chunk-aligned requests. Chunk k covers ticks [k * C, (k + 1) * C - 1] where C is
 * CHUNK_BUCKETS buckets of the tier, so the same chunk always produces the same URL.
 */
export function chunks(from: number, to: number, tier: Tier, settledTick: number): Chunk[] {
  const size = CHUNK_BUCKETS * TIER_TICKS[tier];
  const out: Chunk[] = [];
  for (let k = Math.floor(from / size); k * size <= to; k++) {
    const start = k * size;
    const end = start + size - 1;
    // The daemon treats a range as settled when its last bucket ends at or before the settled tick.
    out.push({ from: start, to: end, settled: end + 1 <= settledTick });
  }
  return out;
}

/** Concatenate chunk results, keep only [from, to], sorted by tick. */
export function merge(parts: Point[][], from: number, to: number): Point[] {
  return parts
    .flat()
    .filter(p => p[0] >= from && p[0] <= to)
    .sort((a, b) => a[0] - b[0]);
}

/** Per-minute rates from per-bucket amounts. */
export function perMinute(points: Point[], tier: Tier): Point[] {
  const minutes = TIER_TICKS[tier] / TICKS_PER_MINUTE;
  return points.map(([t, i, o]) => [t, i / minutes, o / minutes]);
}

/**
 * Fill missing buckets with zeros so charts show gaps in production as zero, not as straight lines between
 * points. Leaves the range before the first point alone (no data is not zero production).
 */
export function fillGaps(points: Point[], tier: Tier, to: number): Point[] {
  const step = TIER_TICKS[tier];
  const first = points[0];
  if (!first) return points;
  const byTick = new Map(points.map(p => [p[0], p]));
  const out: Point[] = [];
  for (let t = first[0]; t <= to; t += step) out.push(byTick.get(t) ?? [t, 0, 0]);
  return out;
}
