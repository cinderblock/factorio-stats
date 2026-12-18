import { lazy, Suspense, useEffect, useState } from 'react';
import { api, type Status, type World } from './api.ts';
import { ago, duration } from './format.ts';
import { useAsync, useNow, useWorld } from './hooks.ts';
import { Events, Planets, Players, ResearchCard } from './components/Cards.tsx';
import { Production } from './components/Production.tsx';
import { BrandMark, ChartIcon, OptionPicker, SlidersIcon } from './components/ui.tsx';

const STATUS_TEXT: Record<Status, string> = {
  running: 'Running',
  idle: 'Idle (no players)',
  stale: 'No recent data',
  unknown: 'Waiting for live data',
};

function worldFromUrl(): string | undefined {
  return new URLSearchParams(location.search).get('world') ?? undefined;
}

// Keep the control panel chunk separate until opened.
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
  const link = (v: View, text: string, icon: React.ReactNode) => (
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
      {icon}
      <span>{text}</span>
    </a>
  );
  return (
    <nav className="views" aria-label="Views">
      {link('stats', 'Stats', <ChartIcon />)}
      {link('control', 'Control', <SlidersIcon />)}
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
    <Suspense fallback={<Message title="Loading control panel…" nav={nav} />}>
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
        {worlds.error.message}. Check that the factorio-stats daemon is running and reload this page.
      </Message>
    );
  if (worlds.data && worlds.data.length === 0)
    return (
      <Message title="No world data yet" nav={nav}>
        Install the factorio-stats mod on your server, point the daemon at its script-output directory, and start the
        game.
      </Message>
    );
  if (!world) return <Message title="Connecting to live telemetry…" nav={nav} />;

  return (
    <div className="app">
      <Header world={world} connected={connected} worlds={worlds.data ?? []} onSelect={setSelected} nav={nav} />
      <main className="main-stack">
        <div className="overview-grid">
          <Players world={world} />
          <Planets world={world} />
          <ResearchCard world={world} />
        </div>
        <Production world={world} />
        <RecentEvents world={world} />
      </main>
      <footer className="app-footer">
        <span>factorio-stats</span>
        <span className="sep" aria-hidden="true">
          ·
        </span>
        <span>mod {world.session?.mod_version ?? '?'}</span>
        <span className="sep" aria-hidden="true">
          ·
        </span>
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
    <header className="topbar">
      <div className="topbar-primary">
        <div className="brand">
          <BrandMark />
          <h1>Factorio Stats</h1>
        </div>
        {nav}
        {worlds.length > 1 && (
          <div className="world-picker">
            <OptionPicker
              label="World"
              compact
              value={world.id}
              options={worlds.map(w => ({ value: w.id, label: w.id }))}
              onChange={onSelect}
            />
          </div>
        )}
      </div>
      <div className="facts" aria-label="Server status">
        <span className={`status ${world.status}`}>
          <span className={`dot ${connected ? 'on' : 'off'}`} aria-hidden="true" />
          <span>{STATUS_TEXT[world.status]}</span>
          {!connected && <span className="status-sub">· Reconnecting…</span>}
        </span>
        <span className="fact">
          <span className="fact-label">Game time</span>
          <strong className="mono">{duration(world.last_tick)}</strong>
        </span>
        {world.last_seen && (
          <span className="fact">
            <span className="fact-label">Updated</span>
            <strong className="mono">{ago(world.last_seen, serverNow)}</strong>
          </span>
        )}
        {world.session && (
          <span className="fact">
            <span className="fact-label">Factorio</span>
            <strong className="mono">{world.session.game_version}</strong>
          </span>
        )}
        {world.speed !== 1 && <span className="tag accent mono">Speed ×{world.speed}</span>}
        {world.backfill && !world.backfill.done && (
          <span className="tag info">Backfilling history… {world.backfill.records} series</span>
        )}
      </div>
    </header>
  );
}

function Message({ title, children, nav }: { title: string; children?: React.ReactNode; nav: React.ReactNode }) {
  return (
    <div className="app">
      <header className="topbar">
        <div className="topbar-primary">
          <div className="brand">
            <BrandMark />
            <h1>Factorio Stats</h1>
          </div>
          {nav}
        </div>
      </header>
      <div className="panel message-card">
        <h2>{title}</h2>
        {children && <p className="muted">{children}</p>}
      </div>
    </div>
  );
}
