// Types and fetchers for the daemon's HTTP API (daemon/src/api.rs).

export type Status = 'running' | 'idle' | 'stale' | 'unknown';
/** `1s` comes from the daemon's memory and covers only the last ten minutes. */
export type Tier = '1s' | '1m' | '10m' | '1h';
export type Kind = 'item' | 'fluid' | 'build' | 'kill' | 'pollution';
export type RateWindow = '5s' | '1m' | '10m' | '1h' | '10h' | '50h';

export interface Session {
  tick: number;
  world: string;
  ticks_played: number;
  game_version: string;
  mod_version: string;
  mods: Record<string, string>;
  seed: number;
  multiplayer: boolean;
  interval: number;
  speed: number;
}

export interface Player {
  index: number;
  online: boolean;
  admin: boolean;
  online_time: number;
  snapshot_tick: number;
  last_online: number;
  joined_tick: number | null;
  last_session_ticks: number | null;
}

export interface Surface {
  name: string;
  index: number;
  planet: string | null;
  platform: string | null;
}

export interface Evolution {
  factor: number;
  time: number;
  pollution: number;
  spawners: number;
}

export interface Research {
  current: string | null;
  progress: number | null;
  queue: string[];
  researched: number;
  total: number;
  last_finished: string | null;
}

export interface BackfillStatus {
  id: number;
  steps: number;
  records: number;
  done: boolean;
}

export interface World {
  id: string;
  epoch: number;
  live_start: number | null;
  session: Session | null;
  last_tick: number;
  ticks_played: number;
  speed: number;
  paused: boolean;
  players_online: number;
  rockets_launched: number;
  last_seen: number | null;
  players: Record<string, Player>;
  surfaces: Surface[];
  evolution: Record<string, Evolution>;
  research: Research | null;
  backfill: BackfillStatus | null;
  status: Status;
  data_version: string;
  now: number;
}

/** [bucket start tick, input, output]: amounts per bucket. */
export type Point = [number, number, number];

export interface SeriesResponse {
  res: Tier;
  res_ticks: number;
  data_version: string;
  points: Point[];
}

export interface Rate {
  surface: string | null;
  name: string;
  quality: string;
  /** Per game minute. */
  input: number;
  output: number;
}

export interface CatalogEntry {
  kind: Kind;
  surface: string;
  name: string;
  quality: string;
}

export interface GameEvent {
  tick: number;
  wall: number | null;
  kind: 'player' | 'research_finished' | 'rocket_launched';
  data: Record<string, unknown>;
}

/** [tick, factor, time, pollution, spawners] */
export type EvolutionPoint = [number, number, number, number, number];

export class ApiError extends Error {
  constructor(
    readonly status: number,
    message: string,
  ) {
    super(message);
  }
}

async function get<T>(path: string, params: Record<string, string | number | undefined> = {}): Promise<T> {
  const query = new URLSearchParams();
  for (const [k, v] of Object.entries(params)) if (v !== undefined) query.set(k, String(v));
  const qs = query.toString();
  const res = await fetch(qs ? `${path}?${qs}` : path);
  if (!res.ok) {
    const body = (await res.json().catch(() => null)) as { error?: string } | null;
    throw new ApiError(res.status, body?.error ?? res.statusText);
  }
  return res.json() as Promise<T>;
}

const w = (id: string) => `/api/worlds/${encodeURIComponent(id)}`;

export const api = {
  worlds: () => get<World[]>('/api/worlds'),
  world: (id: string) => get<World>(w(id)),
  series: (
    id: string,
    p: {
      kind: Kind;
      name: string;
      quality?: string;
      surface?: string;
      res: Tier;
      from: number;
      to: number;
      v?: string;
    },
  ) => get<SeriesResponse>(`${w(id)}/series`, p),
  rates: (id: string, p: { kind: Kind; window: RateWindow; surface?: string; limit?: number }) =>
    get<Rate[]>(`${w(id)}/rates`, p),
  catalog: (id: string) => get<CatalogEntry[]>(`${w(id)}/catalog`),
  events: (id: string, limit = 50) => get<GameEvent[]>(`${w(id)}/events`, { limit }),
  /** Planets the daemon has pictures for; it reads them from the server's Factorio install. */
  planets: () => get<string[]>('/api/planets'),
  evolution: (id: string, p: { surface: string; from?: number; to?: number; points?: number }) =>
    get<EvolutionPoint[]>(`${w(id)}/evolution`, p),
};

/** Live world updates over server-sent events. Returns a function that closes the stream. */
export function subscribe(world: string | undefined, onWorld: (w: World) => void, onError?: () => void): () => void {
  const source = new EventSource(world ? `/api/stream?world=${encodeURIComponent(world)}` : '/api/stream');
  source.addEventListener('world', e => onWorld(JSON.parse((e as MessageEvent<string>).data) as World));
  if (onError) source.onerror = onError;
  return () => source.close();
}
