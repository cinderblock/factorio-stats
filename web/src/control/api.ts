// Types and calls for the daemon's control API (daemon/src/control/api.rs, docs/control-protocol.md).

export type Role = 'observe' | 'interact' | 'player' | 'admin';
export const ROLES: Role[] = ['observe', 'interact', 'player', 'admin'];

export function atLeast(role: Role, needed: Role): boolean {
  return ROLES.indexOf(role) >= ROLES.indexOf(needed);
}

export interface Principal {
  name: string;
  role: Role;
  /** If set, only these actions (exact names, or prefixes ending in `*`). */
  actions: string[] | null;
}

export interface ControlStatus {
  world: string | null;
  tick: number;
  running: boolean;
  players_online: number;
  lockdown: boolean;
  registry_errors: unknown;
  principal: Principal;
  linked_players: string[];
}

/** JSON Schema for one argument, as `daemon/src/control/schema.rs` builds it. */
export interface ParamSchema {
  type?: string | string[];
  description?: string;
  default?: unknown;
  enum?: unknown[];
  minimum?: number;
  maximum?: number;
  maxLength?: number;
  properties?: Record<string, ParamSchema>;
  required?: string[];
  'x-fctl-type'?: string;
}

export interface ArgsSchema {
  properties: Record<string, ParamSchema>;
  required: string[];
}

export interface Action {
  name: string;
  description: string;
  role: Role;
  as_player: boolean;
  rate: { per_minute: number; burst: number } | null;
  args: ArgsSchema;
  allowed: boolean;
}

export interface SignalId {
  type?: string;
  name: string;
  quality?: string;
}

export interface SignalCount {
  signal: SignalId;
  count: number;
}

export interface Channel {
  name: string;
  inputs: SignalCount[];
  outputs: SignalCount[];
  read_role: Role;
  write_role: Role;
}

export type AckStatus = 'done' | 'queued' | 'duplicate' | 'rejected' | 'failed';

export interface Ack {
  id: string;
  status: AckStatus;
  code?: string;
  error?: unknown;
  result?: unknown;
}

export interface Submit {
  args?: Record<string, unknown>;
  as_player?: string;
}

export class ControlError extends Error {
  constructor(
    readonly status: number,
    readonly code: string,
    message: string,
  ) {
    super(message);
  }
}

async function call<T>(token: string, method: string, path: string, body?: unknown): Promise<T> {
  const headers: Record<string, string> = { Authorization: `Bearer ${token}` };
  if (body !== undefined) headers['Content-Type'] = 'application/json';
  const res = await fetch(`/api/control${path}`, {
    method,
    headers,
    body: body === undefined ? undefined : JSON.stringify(body),
  });
  const json = (await res.json().catch(() => null)) as (T & { code?: string; error?: unknown }) | null;
  if (json === null) throw new ControlError(res.status, 'bad_response', `${res.status} ${res.statusText}`);
  // Acks are answers even when the mod refused (422): callers read their status.
  const isAck = typeof json === 'object' && 'id' in json && 'status' in json;
  if (!res.ok && !isAck) {
    throw new ControlError(
      res.status,
      json.code ?? 'error',
      typeof json.error === 'string' ? json.error : res.statusText,
    );
  }
  return json;
}

const enc = encodeURIComponent;

export function controlApi(token: string) {
  return {
    status: () => call<ControlStatus>(token, 'GET', '/status'),
    actions: () => call<Action[]>(token, 'GET', '/actions'),
    run: (name: string, submit: Submit) => call<Ack>(token, 'POST', `/actions/${enc(name)}`, submit),
    channels: () => call<Channel[]>(token, 'GET', '/channels'),
    setOutputs: (channel: string, signals: SignalCount[]) =>
      call<Ack>(token, 'PUT', `/channels/${enc(channel)}/outputs`, { signals }),
  };
}

export type ControlApi = ReturnType<typeof controlApi>;
