import type { GameEvent, World } from '../api.ts';
import { duration, percent, prettyName } from '../format.ts';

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
    <section className="panel">
      <h2>
        Players <span className="muted">{world.players_online} online</span>
      </h2>
      {players.length === 0 ? (
        <p className="muted">Nobody has joined yet.</p>
      ) : (
        <table className="grid">
          <thead>
            <tr>
              <th>Name</th>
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
                    <span className={`dot ${p.online ? 'on' : 'off'}`} />
                    {name || <em>host</em>}
                    {p.admin && <span className="tag">admin</span>}
                  </td>
                  <td className="num">
                    {p.online
                      ? p.joined_tick != null
                        ? duration(world.last_tick - p.joined_tick)
                        : 'online'
                      : `${duration(world.last_tick - p.last_online)} ago`}
                  </td>
                  <td className="num">{duration(total)}</td>
                </tr>
              );
            })}
          </tbody>
        </table>
      )}
    </section>
  );
}

export function Planets({ world }: { world: World }) {
  const planets = Object.entries(world.evolution).sort(([a], [b]) => a.localeCompare(b));
  return (
    <section className="panel">
      <h2>Evolution</h2>
      {planets.length === 0 && <p className="muted">No planets reported yet.</p>}
      <ul className="planets">
        {planets.map(([name, e]) => {
          const img = planetImage(name);
          return (
            <li key={name}>
              {img ? <img src={img} alt="" /> : <span className="planet-placeholder" />}
              <div className="planet-body">
                <div className="planet-head">
                  <strong>{prettyName(name)}</strong>
                  <span className="big">{percent(e.factor)}</span>
                </div>
                <div className="bar" title="Evolution factor">
                  <div style={{ width: percent(e.factor) }} />
                </div>
                <div className="muted small">
                  time {percent(e.time)} · pollution {percent(e.pollution)} · spawners {percent(e.spawners)}
                </div>
              </div>
            </li>
          );
        })}
      </ul>
    </section>
  );
}

export function ResearchCard({ world }: { world: World }) {
  const r = world.research;
  return (
    <section className="panel">
      <h2>Research {r && <span className="muted">{`${r.researched} / ${r.total}`}</span>}</h2>
      {!r ? (
        <p className="muted">No research data yet.</p>
      ) : (
        <>
          {r.current ? (
            <>
              <div className="planet-head">
                <strong>{prettyName(r.current)}</strong>
                <span>{percent(r.progress ?? 0, 0)}</span>
              </div>
              <div className="bar research">
                <div style={{ width: percent(r.progress ?? 0) }} />
              </div>
            </>
          ) : (
            <p className="muted">Nothing being researched.</p>
          )}
          {r.queue.length > 1 && (
            <p className="small muted">
              Next: {r.queue.slice(1, 6).map(prettyName).join(', ')}
              {r.queue.length > 6 && ` +${r.queue.length - 6}`}
            </p>
          )}
          {r.last_finished && <p className="small">Last finished: {prettyName(r.last_finished)}</p>}
        </>
      )}
      <p className="small">
        Rockets launched: <strong>{world.rockets_launched}</strong>
      </p>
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
  return (
    <section className="panel">
      <h2>Recent events</h2>
      {!events?.length ? (
        <p className="muted">Nothing yet.</p>
      ) : (
        <ul className="events">
          {events.map(e => (
            <li key={`${e.tick}-${e.kind}-${JSON.stringify(e.data)}`}>
              <span className="muted small">{duration(world.last_tick - e.tick)} ago</span> {describe(e)}
            </li>
          ))}
        </ul>
      )}
    </section>
  );
}
