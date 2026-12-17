import { useState } from 'react';
import { Button } from 'react-aria-components';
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
    if (e.status === 401) return "That token isn't valid, or it was revoked.";
    if (e.status === 404)
      return 'Web control isn’t turned on in this daemon. Start it with --rcon-addr and --rcon-password-file.';
    return `${e.code}: ${e.message}`;
  }
  return `Can't reach the daemon: ${String(e)}`;
}

function SignIn({ nav, onToken }: { nav: React.ReactNode; onToken: (t: string) => void }) {
  const [value, setValue] = useState('');
  const [error, setError] = useState<string>();
  const [busy, setBusy] = useState(false);
  const submit = async () => {
    const t = value.trim();
    if (!t) return setError('Paste a token');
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
      <header>
        <div className="title">
          <h1>Factorio Control</h1>
          {nav}
        </div>
      </header>
      <form
        className="panel sign-in"
        onSubmit={e => {
          e.preventDefault();
          void submit();
        }}
      >
        <h2>Sign in</h2>
        <TextInput
          label="Access token"
          type="password"
          autoFocus
          value={value}
          onChange={v => {
            setValue(v);
            setError(undefined);
          }}
          error={error}
          description="From the server's owner: factorio-stats control token create --name <you> --role <role>. Kept in this browser until you sign out."
        />
        <Button type="submit" className="button primary" isDisabled={busy}>
          {busy ? 'Checking…' : 'Sign in'}
        </Button>
      </form>
    </div>
  );
}

function Panel({ token, nav, onSignOut }: { token: string; nav: React.ReactNode; onSignOut: () => void }) {
  const control = useControl(token);
  const { status, authError, loadError, live } = control;

  if (authError) {
    return (
      <div className="message">
        <h1>Signed out</h1>
        <p>{explain(authError)}</p>
        <Button className="button primary" onPress={onSignOut}>
          Sign in again
        </Button>
      </div>
    );
  }
  if (!status) {
    return (
      <div className="message">
        <h1>{loadError ? 'Can’t load control' : 'Loading…'}</h1>
        {loadError && <p>{explain(loadError)}</p>}
        {loadError && (
          <Button className="button" onPress={onSignOut}>
            Use a different token
          </Button>
        )}
      </div>
    );
  }

  const errors = registryErrors(status.registry_errors);
  return (
    <div className="app">
      <header>
        <div className="title">
          <h1>Factorio Control</h1>
          {nav}
        </div>
        <div className="facts">
          <span className={`status ${status.running ? 'running' : 'idle'}`}>
            <span className={`dot ${live ? 'on' : 'off'}`} aria-label={live ? 'Live' : 'Reconnecting'} />
            {status.running ? 'Running' : 'Paused or offline: requests wait for it'}
          </span>
          {status.world && <span>{status.world}</span>}
          <span>
            Game time <strong>{duration(status.tick)}</strong>
          </span>
          <span>
            <strong>{status.players_online}</strong> online
          </span>
          {status.lockdown && <span className="tag bad">Lockdown: only observing</span>}
          <span>
            {status.principal.name} <span className="tag">{status.principal.role}</span>
          </span>
          {status.linked_players.length > 0 && <span>Linked: {status.linked_players.join(', ')}</span>}
          <Button className="link-button" onPress={onSignOut}>
            Sign out
          </Button>
        </div>
      </header>
      <main>
        {loadError && <div className="panel warn">Refresh failed: {explain(loadError)}</div>}
        {errors.length > 0 && (
          <div className="panel warn">
            <h2>Mod registration problems</h2>
            <ul>
              {errors.map(e => (
                <li key={e}>{e}</li>
              ))}
            </ul>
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
