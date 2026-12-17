import { lazy, Suspense, useEffect, useState } from 'react';
import { api, type Status, type World } from './api.ts';
import { ago, duration } from './format.ts';
import { useAsync, useNow, useWorld } from './hooks.ts';
import { Events, Planets, Players, ResearchCard } from './components/Cards.tsx';
import { Production } from './components/Production.tsx';

const STATUS_TEXT: Record<Status, string> = {
  running: 'Running',
  idle: 'Idle (no players, likely paused)',
  stale: 'No recent data',
  unknown: 'Waiting for live data',
};

function worldFromUrl(): string | undefined {
  return new URLSearchParams(location.search).get('world') ?? undefined;
}

// The control panel (and React Aria) only loads for people who open it.
const ControlView = lazy(() => import('./control/ControlView.tsx'));

type View = 'stats' | 'control';

function viewFromUrl(): View {
  return new URLSearchParams(location.search).get('view') === 'control' ? 'control' : 'stats';
}

function href(view: View): string {
  const url = new URL(location.href);
  if (view === 'stats') url.searchParams.delete('view');
  else url.searchParams.set('view', view);
  return url.pathname + url.search;
}

/** Links between the stats dashboard and the control panel. */
function Nav({ view, onView }: { view: View; onView: (v: View) => void }) {
  const link = (v: View, text: string) => (
    <a
      href={href(v)}
      aria-current={view === v ? 'page' : undefined}
      onClick={e => {
        if (e.metaKey || e.ctrlKey || e.shiftKey || e.button !== 0) return;
        e.preventDefault();
        history.pushState(null, '', href(v));
        onView(v);
      }}
    >
      {text}
    </a>
  );
  return (
    <nav className="views" aria-label="Views">
      {link('stats', 'Stats')}
      {link('control', 'Control')}
    </nav>
  );
}

export default function App() {
  const [view, setView] = useState(viewFromUrl);
  useEffect(() => {
    const onPop = () => setView(viewFromUrl());
    addEventListener('popstate', onPop);
    return () => removeEventListener('popstate', onPop);
  }, []);
  const nav = <Nav view={view} onView={setView} />;
  if (view === 'stats') return <Stats nav={nav} />;
  return (
    <Suspense fallback={<Message title="Loading…" nav={nav} />}>
      <ControlView nav={nav} />
    </Suspense>
  );
}

function Stats({ nav }: { nav: React.ReactNode }) {
  const worlds = useAsync(api.worlds, 'worlds');
  const [selected, setSelected] = useState(worldFromUrl);
  const id = selected ?? worlds.data?.[0]?.id;
  const { world, connected } = useWorld(id);

  useEffect(() => {
    if (!selected) return;
    const url = new URL(location.href);
    url.searchParams.set('world', selected);
    history.replaceState(null, '', url);
  }, [selected]);

  if (worlds.error)
    return (
      <Message title="Can't reach the daemon" nav={nav}>
        {worlds.error.message}
      </Message>
    );
  if (worlds.data && worlds.data.length === 0)
    return (
      <Message title="No data yet" nav={nav}>
        Install the factorio-stats mod on your server and point the daemon at its script-output directory.
      </Message>
    );
  if (!world) return <Message title="Loading…" nav={nav} />;

  return (
    <div className="app">
      <Header world={world} connected={connected} worlds={worlds.data ?? []} onSelect={setSelected} nav={nav} />
      <main>
        <div className="cards">
          <Players world={world} />
          <Planets world={world} />
          <ResearchCard world={world} />
        </div>
        <Production world={world} />
        <RecentEvents world={world} />
      </main>
      <footer className="muted small">
        factorio-stats · mod {world.session?.mod_version ?? '?'} ·{' '}
        <a href="https://github.com/cinderblock/factorio-stats">source</a>
      </footer>
    </div>
  );
}

function RecentEvents({ world }: { world: World }) {
  const events = useAsync(() => api.events(world.id, 30), `${world.id}|${world.last_tick}|${world.data_version}`);
  return <Events events={events.data} world={world} />;
}

function Header({
  world,
  connected,
  worlds,
  onSelect,
  nav,
}: {
  world: World;
  connected: boolean;
  worlds: World[];
  onSelect: (id: string) => void;
  nav: React.ReactNode;
}) {
  const now = useNow();
  // Ages use the server's clock, offset by how long ago it sent this state.
  const serverNow = world.now + (now - world.now);
  return (
    <header>
      <div className="title">
        <h1>Factorio Stats</h1>
        {nav}
        {worlds.length > 1 && (
          <select value={world.id} onChange={e => onSelect(e.target.value)} aria-label="World">
            {worlds.map(w => (
              <option key={w.id} value={w.id}>
                {w.id}
              </option>
            ))}
          </select>
        )}
      </div>
      <div className="facts">
        <span className={`status ${world.status}`} title={connected ? 'Live stream connected' : 'Reconnecting…'}>
          <span className={`dot ${connected ? 'on' : 'off'}`} />
          {STATUS_TEXT[world.status]}
        </span>
        <span>
          Game time <strong>{duration(world.last_tick)}</strong>
        </span>
        {world.last_seen && <span>Updated {ago(world.last_seen, serverNow)}</span>}
        {world.session && <span>Factorio {world.session.game_version}</span>}
        {world.speed !== 1 && <span>Speed ×{world.speed}</span>}
        {world.backfill && !world.backfill.done && (
          <span className="tag">Backfilling history… {world.backfill.records} series</span>
        )}
      </div>
    </header>
  );
}

function Message({ title, children, nav }: { title: string; children?: React.ReactNode; nav: React.ReactNode }) {
  return (
    <div className="message">
      {nav}
      <h1>{title}</h1>
      {children && <p>{children}</p>}
    </div>
  );
}
