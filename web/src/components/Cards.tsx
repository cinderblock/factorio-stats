import { useState } from 'react';
import type { GameEvent, World } from '../api.ts';
import { duration, percent, prettyName } from '../format.ts';
import { FlaskIcon, GlobeIcon, PulseIcon, RocketIcon, TimeButton, UsersIcon, ZoneToggle } from './ui.tsx';

const planetImages = import.meta.glob<string>('../assets/planets/*.png', { eager: true, import: 'default' });

function planetImage(name: string): string | undefined {
  return planetImages[`../assets/planets/${name}.png`];
}

export function Players({ world }: { world: World }) {
  const players = Object.entries(world.players).sort(([an, a], [bn, b]) => {
    if (a.online !== b.online) return a.online ? -1 : 1;
    // Online: longest session first. Offline: most recently seen first.
    if (a.online) return (a.joined_tick ?? 0) - (b.joined_tick ?? 0) || an.localeCompare(bn);
    return b.last_online - a.last_online || an.localeCompare(bn);
  });

  return (
    <section className="panel card" aria-labelledby="players-heading">
      <div className="panel-head">
        <h2 id="players-heading">
          <UsersIcon />
          <span>Players</span>
        </h2>
        <span className={`metric-pill ${world.players_online > 0 ? 'good' : ''}`}>
          <span className={`dot ${world.players_online > 0 ? 'on' : 'off'}`} aria-hidden="true" />
          <span className="mono">{world.players_online}</span> online
        </span>
      </div>
      {players.length === 0 ? (
        <div className="empty-state">
          <p className="muted">Nobody has joined this world yet.</p>
        </div>
      ) : (
        <div className="table-wrap">
          <table className="grid">
            <thead>
              <tr>
                <th>Player</th>
                <th className="num">Session</th>
                <th className="num">Total</th>
              </tr>
            </thead>
            <tbody>
              {players.map(([name, p]) => {
                const total = p.online_time + (p.online ? world.last_tick - p.snapshot_tick : 0);
                return (
                  <tr key={name} className={p.online ? '' : 'muted'}>
                    <td>
                      <span className="player-cell">
                        <span className={`dot ${p.online ? 'on' : 'off'}`} aria-hidden="true" />
                        <span>{name || <em>host</em>}</span>
                        {p.admin && <span className="role-badge admin">admin</span>}
                      </span>
                    </td>
                    <td className="num mono">
                      {p.online
                        ? p.joined_tick != null
                          ? duration(world.last_tick - p.joined_tick)
                          : 'online'
                        : `${duration(world.last_tick - p.last_online)} ago`}
                    </td>
                    <td className="num mono">{duration(total)}</td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        </div>
      )}
    </section>
  );
}

export function Planets({ world }: { world: World }) {
  const planets = Object.entries(world.evolution).sort(([a], [b]) => a.localeCompare(b));
  return (
    <section className="panel card" aria-labelledby="evolution-heading">
      <div className="panel-head">
        <h2 id="evolution-heading">
          <GlobeIcon />
          <span>Evolution</span>
        </h2>
        {planets.length > 0 && (
          <span className="muted small mono">
            {planets.length} {planets.length === 1 ? 'planet' : 'planets'}
          </span>
        )}
      </div>
      {planets.length === 0 ? (
        <div className="empty-state">
          <p className="muted">No planets reported yet.</p>
        </div>
      ) : (
        <ul className="planets">
          {planets.map(([name, e]) => {
            const img = planetImage(name);
            const pct = Math.round(e.factor * 1000) / 10;
            return (
              <li key={name} className="planet-item">
                <div className="planet-orb">
                  {img ? <img src={img} alt="" /> : <span className="planet-placeholder" aria-hidden="true" />}
                </div>
                <div className="planet-body">
                  <div className="planet-head">
                    <strong>{prettyName(name)}</strong>
                    <span className="big mono">{percent(e.factor)}</span>
                  </div>
                  <div
                    className="bar"
                    role="progressbar"
                    aria-label={`${prettyName(name)} evolution factor`}
                    aria-valuemin={0}
                    aria-valuemax={100}
                    aria-valuenow={pct}
                  >
                    <div style={{ width: percent(e.factor) }} />
                  </div>
                  <div className="evo-breakdown">
                    <span>
                      <span className="evo-k">Time</span> <strong className="mono">{percent(e.time)}</strong>
                    </span>
                    <span>
                      <span className="evo-k">Pollution</span> <strong className="mono">{percent(e.pollution)}</strong>
                    </span>
                    <span>
                      <span className="evo-k">Spawners</span> <strong className="mono">{percent(e.spawners)}</strong>
                    </span>
                  </div>
                </div>
              </li>
            );
          })}
        </ul>
      )}
    </section>
  );
}

export function ResearchCard({ world }: { world: World }) {
  const r = world.research;
  const completedRatio = r && r.total > 0 ? r.researched / r.total : 0;
  return (
    <section className="panel card" aria-labelledby="research-heading">
      <div className="panel-head">
        <h2 id="research-heading">
          <FlaskIcon />
          <span>Research</span>
        </h2>
        {r && (
          <span className="metric-pill mono">
            {r.researched} / {r.total}
          </span>
        )}
      </div>
      <div className="research-body">
        {!r ? (
          <p className="muted">No research data yet.</p>
        ) : (
          <>
            {r.current ? (
              <div className="active-research">
                <div className="planet-head">
                  <strong>{prettyName(r.current)}</strong>
                  <span className="mono info-text">{percent(r.progress ?? 0, 0)}</span>
                </div>
                <div
                  className="bar research"
                  role="progressbar"
                  aria-label={`${prettyName(r.current)} research progress`}
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={Math.round((r.progress ?? 0) * 100)}
                >
                  <div style={{ width: percent(r.progress ?? 0) }} />
                </div>
              </div>
            ) : (
              <p className="muted">Nothing being researched right now.</p>
            )}
            {r.queue.length > 1 && (
              <div className="queue-row">
                <span className="small muted">Up next</span>
                <div className="queue-tags">
                  {r.queue.slice(1, 5).map(tech => (
                    <span key={tech} className="tag">
                      {prettyName(tech)}
                    </span>
                  ))}
                  {r.queue.length > 5 && <span className="tag muted">+{r.queue.length - 5} more</span>}
                </div>
              </div>
            )}
            {r.last_finished && (
              <p className="small muted">
                Last finished: <strong className="text-primary">{prettyName(r.last_finished)}</strong>
              </p>
            )}
            {r.total > 0 && (
              <div className="tech-tree-progress">
                <div className="planet-head small muted">
                  <span>Tech tree</span>
                  <span className="mono">{percent(completedRatio, 0)}</span>
                </div>
                <div
                  className="bar subtle"
                  role="progressbar"
                  aria-label="Overall tech tree completion"
                  aria-valuemin={0}
                  aria-valuemax={100}
                  aria-valuenow={Math.round(completedRatio * 100)}
                >
                  <div style={{ width: percent(completedRatio) }} />
                </div>
              </div>
            )}
          </>
        )}
      </div>
      <div className="rocket-strip">
        <span className="rocket-label">
          <RocketIcon />
          <span>Rockets launched</span>
        </span>
        <strong className="big mono">{world.rockets_launched.toLocaleString()}</strong>
      </div>
    </section>
  );
}

function describe(e: GameEvent): string {
  const d = e.data;
  switch (e.kind) {
    case 'player': {
      const reason = d.reason && d.reason !== 'quit' ? ` (${String(d.reason).replace(/_/g, ' ')})` : '';
      return `${String(d.name ?? 'Someone')} ${d.event === 'joined' ? 'joined' : 'left'}${reason}`;
    }
    case 'research_finished':
      return `Researched ${prettyName(String(d.name))}`;
    case 'rocket_launched':
      return `Rocket launched${d.surface ? ` from ${prettyName(String(d.surface))}` : ''}`;
    default:
      return e.kind;
  }
}

export function Events({ events, world }: { events: GameEvent[] | undefined; world: World }) {
  const [utc, setUtc] = useState(false);
  const hasWallTimes = Boolean(events?.some(e => e.wall != null));

  return (
    <section className="panel" aria-labelledby="events-heading">
      <div className="panel-head">
        <h2 id="events-heading">
          <PulseIcon />
          <span>Recent events</span>
        </h2>
        {hasWallTimes && <ZoneToggle utc={utc} onChange={setUtc} />}
      </div>
      {!events?.length ? (
        <p className="muted">No recent events recorded yet.</p>
      ) : (
        <ul className="events">
          {events.map(e => (
            <li key={`${e.tick}-${e.kind}-${JSON.stringify(e.data)}`} className="event-row">
              <span className={`event-kind-dot ${e.kind}`} aria-hidden="true" />
              <span className="event-desc">{describe(e)}</span>
              <span className="event-meta">
                <span className="muted small mono">{duration(world.last_tick - e.tick)} ago</span>
                {e.wall != null && (
                  <TimeButton ms={e.wall} utc={utc} onToggleUtc={() => setUtc(u => !u)} nowMs={world.now} />
                )}
              </span>
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
