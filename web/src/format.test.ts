import { expect, test } from 'bun:test';
import { ago, amount, duration, prettyName, TICKS_PER_DAY, TICKS_PER_HOUR, TICKS_PER_MINUTE } from './format.ts';

test('duration', () => {
  expect(duration(0)).toBe('0s');
  expect(duration(59 * 60)).toBe('59s');
  expect(duration(12 * TICKS_PER_MINUTE)).toBe('12m');
  expect(duration(3 * TICKS_PER_HOUR + 5 * TICKS_PER_MINUTE)).toBe('3h 05m');
  expect(duration(2 * TICKS_PER_DAY + 4 * TICKS_PER_HOUR)).toBe('2d 04h');
});

test('ago', () => {
  expect(ago(1000, 2000)).toBe('just now');
  expect(ago(0, 30_000)).toBe('30s ago');
  expect(ago(0, 5 * 60_000)).toBe('5m ago');
  expect(ago(0, 3 * 3_600_000)).toBe('3h ago');
});

test('amount', () => {
  expect(amount(0)).toBe('0');
  expect(amount(0.25)).toBe('0.25');
  expect(amount(5)).toBe('5');
  expect(amount(5.5)).toBe('5.5');
  expect(amount(950)).toBe('950');
  expect(amount(9500)).toBe('9.5k');
  expect(amount(12_345)).toBe('12k');
  expect(amount(3_400_000)).toBe('3.4M');
  expect(amount(-2000)).toBe('-2k');
});

test('prettyName', () => {
  expect(prettyName('iron-gear-wheel')).toBe('Iron gear wheel');
});
