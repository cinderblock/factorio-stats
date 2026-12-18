import { useState } from 'react';
import { Button } from 'react-aria-components';
import { BrandMark, KeyIcon, ShieldAlertIcon } from '../components/ui.tsx';
import { duration } from '../format.ts';
import { controlApi, ControlError } from './api.ts';
import { Actions } from './Actions.tsx';
import { Activity } from './Activity.tsx';
import { Channels } from './Channels.tsx';
import { TextInput } from './fields.tsx';
import { storedToken, storeToken, useControl } from './useControl.ts';

export default function ControlView({ nav }: { nav: React.ReactNode }) {
  const [token, setToken] = useState(storedToken);
  const signOut = () => {
    storeToken(null);
    setToken(null);
  };
  if (!token) {
    return (
      <SignIn
        nav={nav}
        onToken={t => {
          storeToken(t);
          setToken(t);
        }}
      />
    );
  }
  return <Panel key={token} token={token} nav={nav} onSignOut={signOut} />;
}

function explain(e: unknown): string {
  if (e instanceof ControlError) {
    if (e.status === 401)
      return "That token isn't valid, or it was revoked. Ask the server owner for a new token and try again.";
    if (e.status === 404)
      return "Web control isn't enabled on this daemon. Start it with --rcon-addr and --rcon-password-file, then reload.";
    if (e.status === 429) return 'Too many requests. Wait a few seconds and try again.';
    return `${e.code}: ${e.message}`;
  }
  return `Can't reach the daemon (${String(e)}). Check that the server is running and reload this page.`;
}

function SignIn({ nav, onToken }: { nav: React.ReactNode; onToken: (t: string) => void }) {
  const [value, setValue] = useState('');
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);

  const submit = async () => {
    const t = value.trim();
    if (!t) return setError('Paste an access token from the server owner to continue.');
    setBusy(true);
    try {
      await controlApi(t).status();
      onToken(t);
    } catch (e) {
      setError(explain(e));
    } finally {
      setBusy(false);
    }
  };

  return (
    <div className="app">
      <header className="topbar">
        <div className="topbar-primary">
          <div className="brand">
            <BrandMark />
            <h1>Factorio Control</h1>
          </div>
          {nav}
        </div>
      </header>
      <main className="signin-shell">
        <form
          className="panel sign-in"
          onSubmit={e => {
            e.preventDefault();
            void submit();
          }}
        >
          <div className="signin-head">
            <span className="signin-badge" aria-hidden="true">
              <KeyIcon />
            </span>
            <div>
              <h2>Sign in</h2>
              <p className="muted small">
                Run game actions, edit web combinator channels, and follow live events from your browser.
              </p>
            </div>
          </div>

          <TextInput
            label="Access token"
            type="password"
            revealable
            autoFocus
            placeholder="fctl_…"
            value={value}
            onChange={v => {
              setValue(v);
              setError(undefined);
            }}
            error={error}
            description="Stored only in this browser until you sign out."
          />

          <div className="form-actions">
            <Button type="submit" className="button primary" isDisabled={busy}>
              {busy ? 'Checking token…' : 'Sign in'}
            </Button>
          </div>

          <div className="signin-help">
            <p className="small muted">Need a token? Ask the server owner to create one on the host:</p>
            <pre className="cmd-block mono">
              <code>factorio-stats control token create --name &lt;you&gt; --role &lt;role&gt;</code>
            </pre>
          </div>
        </form>
      </main>
    </div>
  );
}

function Panel({ token, nav, onSignOut }: { token: string; nav: React.ReactNode; onSignOut: () => void }) {
  const control = useControl(token);
  const { status, authError, loadError, live } = control;

  if (authError) {
    return (
      <div className="app">
        <header className="topbar">
          <div className="topbar-primary">
            <div className="brand">
              <BrandMark />
              <h1>Factorio Control</h1>
            </div>
            {nav}
          </div>
        </header>
        <div className="panel message-card">
          <h2>Signed out</h2>
          <p className="muted">{explain(authError)}</p>
          <Button className="button primary" onPress={onSignOut}>
            Sign in again
          </Button>
        </div>
      </div>
    );
  }

  if (!status) {
    return (
      <div className="app">
        <header className="topbar">
          <div className="topbar-primary">
            <div className="brand">
              <BrandMark />
              <h1>Factorio Control</h1>
            </div>
            {nav}
          </div>
        </header>
        <div className="panel message-card">
          <h2>{loadError ? "Can't load control panel" : 'Connecting to control stream…'}</h2>
          {loadError && <p className="muted">{explain(loadError)}</p>}
          {loadError && (
            <Button className="button subtle" onPress={onSignOut}>
              Use a different token
            </Button>
          )}
        </div>
      </div>
    );
  }

  const errors = registryErrors(status.registry_errors);

  return (
    <div className="app">
      <header className="topbar">
        <div className="topbar-primary">
          <div className="brand">
            <BrandMark />
            <h1>Factorio Control</h1>
          </div>
          {nav}
        </div>
        <div className="facts" aria-label="Control status and session">
          <span className={`status ${status.running ? 'running' : 'idle'}`}>
            <span className={`dot ${live ? 'on' : 'off'}`} aria-label={live ? 'Live' : 'Reconnecting'} />
            <span>{status.running ? 'Running' : 'Paused or offline: requests wait for it'}</span>
            {!live && <span className="status-sub">· Reconnecting…</span>}
          </span>
          {status.world && (
            <span className="fact">
              <span className="fact-label">World</span>
              <strong className="mono">{status.world}</strong>
            </span>
          )}
          <span className="fact">
            <span className="fact-label">Game time</span>
            <strong className="mono">{duration(status.tick)}</strong>
          </span>
          <span className="fact">
            <strong className="mono">{status.players_online}</strong>
            <span className="fact-label">online</span>
          </span>
          <span className="identity-cluster">
            <span className="principal-name">{status.principal.name}</span>
            <span className={`role-badge ${status.principal.role}`}>{status.principal.role}</span>
            {status.linked_players.length > 0 && (
              <span className="tag">Linked: {status.linked_players.join(', ')}</span>
            )}
          </span>
          <Button className="button subtle compact-btn" onPress={onSignOut}>
            Sign out
          </Button>
        </div>
      </header>

      <main className="main-stack">
        {status.lockdown && (
          <div className="panel banner warn" role="alert">
            <ShieldAlertIcon />
            <div>
              <strong>Lockdown active — observe only.</strong>{' '}
              <span className="muted">
                Actions above the observe role are blocked. An in-game admin can run{' '}
                <code className="mono">/fctl lockdown off</code> to lift lockdown.
              </span>
            </div>
          </div>
        )}

        {loadError && (
          <div className="panel banner warn" role="alert">
            <ShieldAlertIcon />
            <div>
              <strong>Refresh failed.</strong> <span className="muted">{explain(loadError)}</span>
            </div>
          </div>
        )}

        {errors.length > 0 && (
          <div className="panel banner warn" role="alert">
            <ShieldAlertIcon />
            <div className="banner-body">
              <h2>Mod registration problems</h2>
              <p className="small muted">
                Some mod manifests had invalid entries and were skipped. Fix the manifest in the listed mod and reload.
              </p>
              <ul className="error-list mono small">
                {errors.map(e => (
                  <li key={e}>{e}</li>
                ))}
              </ul>
            </div>
          </div>
        )}

        <div className="control-grid">
          <Actions control={control} />
          <div className="control-side">
            <Channels control={control} />
            <Activity control={control} />
          </div>
        </div>
      </main>
    </div>
  );
}

/** The mod sends a list, or `{}` when empty (Lua can't tell an empty array from an empty object). */
function registryErrors(value: unknown): string[] {
  const text = (v: unknown) => (typeof v === 'string' ? v : JSON.stringify(v));
  if (Array.isArray(value)) return value.map(text);
  if (value && typeof value === 'object') return Object.entries(value).map(([k, v]) => `${k}: ${text(v)}`);
  return [];
}
