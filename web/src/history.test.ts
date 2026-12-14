import { describe, expect, test } from 'bun:test';
import { CHUNK_BUCKETS, chunks, fillGaps, merge, perMinute, tierFor } from './history.ts';
import { TICKS_PER_DAY, TICKS_PER_HOUR, TICKS_PER_MINUTE } from './format.ts';
import type { Point } from './api.ts';

describe('tierFor', () => {
  test('seconds for the last ten minutes, minutes up to a day, then ten minutes, then hours', () => {
    expect(tierFor(10 * TICKS_PER_MINUTE)).toBe('1s');
    expect(tierFor(10 * TICKS_PER_MINUTE + 1)).toBe('1m');
    expect(tierFor(6 * TICKS_PER_HOUR)).toBe('1m');
    expect(tierFor(TICKS_PER_DAY)).toBe('1m');
    expect(tierFor(3 * TICKS_PER_DAY)).toBe('10m');
    expect(tierFor(30 * TICKS_PER_DAY)).toBe('1h');
  });
});

describe('chunks', () => {
  const size = CHUNK_BUCKETS * TICKS_PER_MINUTE;

  test('aligned to fixed boundaries regardless of the requested range', () => {
    const a = chunks(100, size + 5, '1m', 0);
    const b = chunks(size - 1, size * 2 - 1, '1m', 0);
    expect(a.map(c => c.from)).toEqual([0, size]);
    expect(b.map(c => c.from)).toEqual([0, size]);
    expect(a[1]).toEqual(b[1]!);
  });

  test('only chunks ending at or before the settled tick are settled', () => {
    const c = chunks(0, 3 * size - 1, '1m', 2 * size);
    expect(c.map(x => x.settled)).toEqual([true, true, false]);
  });
});

describe('merge', () => {
  test('flattens, trims to the range and sorts', () => {
    const parts: Point[][] = [
      [
        [3600, 3, 0],
        [0, 1, 0],
      ],
      [[7200, 5, 0]],
    ];
    expect(merge(parts, 1, 7200)).toEqual([
      [3600, 3, 0],
      [7200, 5, 0],
    ]);
  });
});

describe('perMinute', () => {
  test('divides by bucket length in minutes', () => {
    expect(perMinute([[0, 600, 60]], '10m')).toEqual([[0, 60, 6]]);
    expect(perMinute([[0, 600, 60]], '1m')).toEqual([[0, 600, 60]]);
  });
});

describe('fillGaps', () => {
  test('zeros between and after points, nothing before the first', () => {
    const m = TICKS_PER_MINUTE;
    expect(
      fillGaps(
        [
          [m, 1, 1],
          [3 * m, 2, 2],
        ],
        '1m',
        4 * m,
      ),
    ).toEqual([
      [m, 1, 1],
      [2 * m, 0, 0],
      [3 * m, 2, 2],
      [4 * m, 0, 0],
    ]);
    expect(fillGaps([], '1m', 100)).toEqual([]);
  });
});
