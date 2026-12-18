export const TICKS_PER_SECOND = 60;
export const TICKS_PER_MINUTE = 60 * TICKS_PER_SECOND;
export const TICKS_PER_HOUR = 60 * TICKS_PER_MINUTE;
export const TICKS_PER_DAY = 24 * TICKS_PER_HOUR;

/** Game time as a compact duration: "45s", "12m", "3h 05m", "2d 04h". */
export function duration(ticks: number): string {
  const s = Math.max(0, Math.floor(ticks / TICKS_PER_SECOND));
  if (s < 60) return `${s}s`;
  const m = Math.floor(s / 60);
  if (m < 60) return `${m}m`;
  const h = Math.floor(m / 60);
  if (h < 24) return `${h}h ${String(m % 60).padStart(2, '0')}m`;
  const d = Math.floor(h / 24);
  return `${d}d ${String(h % 24).padStart(2, '0')}h`;
}

/** Elapsed real time since a unix-ms timestamp, relative to `now`. */
export function ago(ms: number, now: number): string {
  const s = Math.max(0, Math.round((now - ms) / 1000));
  if (s < 5) return 'just now';
  if (s < 60) return `${s}s ago`;
  if (s < 3600) return `${Math.round(s / 60)}m ago`;
  if (s < 86400) return `${Math.round(s / 3600)}h ago`;
  return `${Math.round(s / 86400)}d ago`;
}

/** Short number: 950, 9.5k, 12k, 3.4M. */
export function amount(n: number): string {
  const a = Math.abs(n);
  if (a === 0) return '0';
  if (a < 10) return n.toFixed(a < 1 ? 2 : 1).replace(/\.0+$/, '');
  if (a < 1000) return Math.round(n).toString();
  for (const [div, unit] of [
    [1e12, 'T'],
    [1e9, 'G'],
    [1e6, 'M'],
    [1e3, 'k'],
  ] as const) {
    if (a >= div) {
      const v = n / div;
      return `${Math.abs(v) < 10 ? v.toFixed(1).replace(/\.0$/, '') : Math.round(v)}${unit}`;
    }
  }
  return String(n);
}

export function percent(fraction: number, digits = 1): string {
  return `${(fraction * 100).toFixed(digits)}%`;
}

/** "iron-gear-wheel" → "Iron gear wheel" */
export function prettyName(name: string): string {
  const s = name.replace(/[-_]/g, ' ');
  return s.charAt(0).toUpperCase() + s.slice(1);
}

function pad2(n: number): string {
  return String(n).padStart(2, '0');
}

/** Calendar date as YYYY-MM-DD in local time or UTC. */
export function formatDate(ms: number, utc = false): string {
  const d = new Date(ms);
  const y = utc ? d.getUTCFullYear() : d.getFullYear();
  const m = (utc ? d.getUTCMonth() : d.getMonth()) + 1;
  const day = utc ? d.getUTCDate() : d.getDate();
  return `${y}-${pad2(m)}-${pad2(day)}`;
}

/** Wall-clock time: local 12-hour with short zone, or UTC (HH:MM:SS UTC). */
export function formatClock(ms: number, utc = false): string {
  const d = new Date(ms);
  if (utc) return `${d.toISOString().slice(11, 19)} UTC`;
  return d.toLocaleTimeString(undefined, {
    hour: 'numeric',
    minute: '2-digit',
    second: '2-digit',
    hour12: true,
    timeZoneName: 'short',
  });
}

/** Clock time, prefixed with YYYY-MM-DD when on a different day than `nowMs` (or when `alwaysDate` is true). */
export function formatDateTime(ms: number, utc = false, nowMs?: number, alwaysDate = false): string {
  const time = formatClock(ms, utc);
  if (alwaysDate || (nowMs !== undefined && formatDate(ms, utc) !== formatDate(nowMs, utc))) {
    return `${formatDate(ms, utc)} ${time}`;
  }
  return time;
}
