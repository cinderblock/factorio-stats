import { useCallback, useEffect, useMemo, useRef, useState } from 'react';
import {
  controlApi,
  ControlError,
  type Ack,
  type Action,
  type Channel,
  type ControlApi,
  type ControlStatus,
  type SignalCount,
  type Submit,
} from './api.ts';
import { readStream, StreamError, type SseEvent } from './sse.ts';

const TOKEN_KEY = 'factorio-control-token';
const MAX_ACTIVITY = 100;

export function storedToken(): string | null {
  return localStorage.getItem(TOKEN_KEY);
}

export function storeToken(token: string | null) {
  if (token) localStorage.setItem(TOKEN_KEY, token);
  else localStorage.removeItem(TOKEN_KEY);
}

/** A request this page sent, updated as its ack and result arrive. */
export interface RequestEntry {
  type: 'request';
  key: string;
  at: number;
  action: string;
  args?: Record<string, unknown>;
  as_player?: string;
  ack?: Ack;
  /** A refusal from the daemon (no ack). */
  error?: ControlError;
  result?: { ok: boolean; result?: unknown; error?: unknown };
}

/** An event a mod published, or (for admins) the result of someone else's request. */
export interface EventEntry {
  type: 'event';
  key: string;
  at: number;
  topic: string;
  data?: unknown;
  /** For results: whether the action succeeded. */
  ok?: boolean;
}

export type ActivityEntry = RequestEntry | EventEntry;

export interface Control {
  api: ControlApi;
  status: ControlStatus | undefined;
  actions: Action[] | undefined;
  channels: Channel[] | undefined;
  activity: ActivityEntry[];
  /** Whether the live stream is connected. */
  live: boolean;
  /** Fatal: the token stopped working. */
  authError: ControlError | undefined;
  /** The last failed refresh, if any. */
  loadError: Error | undefined;
  run: (action: string, submit: Submit) => Promise<RequestEntry>;
  setOutputs: (channel: string, signals: SignalCount[]) => Promise<RequestEntry>;
}

interface ResultUpdate {
  id: string;
  principal: string;
  action: string;
  ok: boolean;
  result?: unknown;
  error?: unknown;
}

/** Everything the control view shows, kept current over the stream. */
export function useControl(token: string): Control {
  const api = useMemo(() => controlApi(token), [token]);
  const [status, setStatus] = useState<ControlStatus>();
  const [actions, setActions] = useState<Action[]>();
  const [channels, setChannels] = useState<Channel[]>();
  const [activity, setActivity] = useState<ActivityEntry[]>([]);
  const [live, setLive] = useState(false);
  const [authError, setAuthError] = useState<ControlError>();
  const [loadError, setLoadError] = useState<Error>();

  const add = useCallback((entry: ActivityEntry) => {
    setActivity(list => [entry, ...list.filter(e => e.key !== entry.key)].slice(0, MAX_ACTIVITY));
  }, []);

  const refresh = useCallback(async () => {
    try {
      const [s, a, c] = await Promise.all([api.status(), api.actions(), api.channels()]);
      setStatus(s);
      setActions(a);
      setChannels(c);
      setLoadError(undefined);
    } catch (e) {
      if (e instanceof ControlError && e.status === 401) setAuthError(e);
      else setLoadError(e as Error);
    }
  }, [api]);

  // Results can arrive before the POST answers (the mod acks and writes the result in the same tick).
  const early = useRef(new Map<string, ResultUpdate>());
  const sent = useRef(new Set<string>());
  const me = useRef<string>(undefined);
  me.current = status?.principal.name;
  const channelNames = useRef(new Set<string>());
  channelNames.current = new Set(channels?.map(c => c.name));

  const onEvent = useCallback(
    (e: SseEvent) => {
      const data = e.data ? (JSON.parse(e.data) as unknown) : undefined;
      switch (e.event) {
        case 'status': {
          const s = data as { running: boolean; lockdown: boolean; tick: number };
          setStatus(prev => prev && { ...prev, running: s.running, lockdown: s.lockdown, tick: s.tick });
          break;
        }
        case 'signals':
        case 'outputs': {
          const u = data as { channel: string; inputs?: SignalCount[]; outputs?: SignalCount[] };
          if (!channelNames.current.has(u.channel)) {
            void refresh();
            break;
          }
          setChannels(list =>
            list?.map(c =>
              c.name !== u.channel
                ? c
                : e.event === 'signals'
                  ? { ...c, inputs: u.inputs ?? [] }
                  : { ...c, outputs: u.outputs ?? [] },
            ),
          );
          break;
        }
        case 'result': {
          const r = data as ResultUpdate;
          const result = { ok: r.ok, result: r.result, error: r.error };
          if (sent.current.has(r.id)) {
            setActivity(list => list.map(x => (x.key === r.id && x.type === 'request' ? { ...x, result } : x)));
          } else if (r.principal === me.current) {
            // Ours, and the POST hasn't answered yet (or another tab sent it).
            early.current.set(r.id, r);
            if (early.current.size > MAX_ACTIVITY) early.current.delete(early.current.keys().next().value!);
          } else {
            add({
              type: 'event',
              key: r.id,
              at: Date.now(),
              topic: `${r.action} by ${r.principal}`,
              data: r.ok ? r.result : r.error,
              ok: r.ok,
            });
          }
          break;
        }
        case 'event': {
          const ev = data as { topic: string; data?: unknown };
          add({ type: 'event', key: crypto.randomUUID(), at: Date.now(), topic: ev.topic, data: ev.data });
          break;
        }
        case 'lagged':
          void refresh();
          break;
      }
    },
    [add, refresh],
  );

  // The live stream, reconnecting with backoff. Every (re)connect refetches, since updates may have been missed.
  useEffect(() => {
    const abort = new AbortController();
    let delay = 1000;
    void (async () => {
      while (!abort.signal.aborted) {
        try {
          await refresh();
          await readStream(
            '/api/control/stream',
            token,
            e => {
              setLive(true);
              delay = 1000;
              onEvent(e);
            },
            abort.signal,
          );
        } catch (e) {
          if (abort.signal.aborted) return;
          if (e instanceof StreamError && e.status === 401) {
            setAuthError(new ControlError(401, 'unauthorized', e.message));
            setLive(false);
            return;
          }
        }
        setLive(false);
        await new Promise(r => setTimeout(r, delay));
        delay = Math.min(delay * 2, 30_000);
      }
    })();
    return () => abort.abort();
  }, [token, refresh, onEvent]);

  const send = useCallback(
    async (entry: RequestEntry, call: () => Promise<Ack>): Promise<RequestEntry> => {
      add(entry);
      let done: RequestEntry;
      try {
        const ack = await call();
        sent.current.add(ack.id);
        const r = early.current.get(ack.id);
        early.current.delete(ack.id);
        done = { ...entry, key: ack.id, ack, result: r && { ok: r.ok, result: r.result, error: r.error } };
      } catch (e) {
        if (e instanceof ControlError && e.status === 401) setAuthError(e);
        done = { ...entry, error: e instanceof ControlError ? e : new ControlError(0, 'network', String(e)) };
      }
      // Re-key by request id so stream results find it.
      setActivity(list => list.map(x => (x.key === entry.key ? done : x)));
      return done;
    },
    [add],
  );

  const run = useCallback(
    (action: string, submit: Submit) =>
      send({ type: 'request', key: crypto.randomUUID(), at: Date.now(), action, ...submit }, () =>
        api.run(action, submit),
      ),
    [api, send],
  );

  const setOutputs = useCallback(
    (channel: string, signals: SignalCount[]) =>
      send(
        {
          type: 'request',
          key: crypto.randomUUID(),
          at: Date.now(),
          action: 'fctl.signals.set',
          args: { channel, signals },
        },
        () => api.setOutputs(channel, signals),
      ),
    [api, send],
  );

  return { api, status, actions, channels, activity, live, authError, loadError, run, setOutputs };
}
