import { useMemo, useState } from 'react';
import { Button, Disclosure, DisclosurePanel, Heading } from 'react-aria-components';
import { atLeast, type Action, type ControlStatus } from './api.ts';
import { buildArgs, fieldsOf, groupOf, initialValues, type Values } from './args.ts';
import { ArgField, Chips, TextInput } from './fields.tsx';
import { RequestSummary } from './Activity.tsx';
import type { Control, RequestEntry } from './useControl.ts';

export function Actions({ control }: { control: Control }) {
  const { actions, status } = control;
  const [showAll, setShowAll] = useState(false);
  const groups = useMemo(() => {
    const visible = (actions ?? []).filter(a => showAll || a.allowed);
    const map = new Map<string, Action[]>();
    for (const a of [...visible].sort((x, y) => x.name.localeCompare(y.name))) {
      const g = groupOf(a.name);
      map.set(g, [...(map.get(g) ?? []), a]);
    }
    return [...map];
  }, [actions, showAll]);
  if (!actions || !status) return <section className="panel">Loading actions…</section>;
  const hidden = actions.filter(a => !a.allowed).length;

  return (
    <section className="panel actions" aria-labelledby="actions-title">
      <h2 id="actions-title">
        Actions <span className="muted">{actions.length - hidden} you can run</span>
      </h2>
      {groups.length === 0 && <p className="muted">No actions you can run. Ask an admin for a role or allowlist.</p>}
      {groups.map(([group, list]) => (
        <div key={group} className="action-group">
          <h3 className="muted">{group}</h3>
          {list.map(a => (
            <ActionItem key={a.name} action={a} control={control} status={status} />
          ))}
        </div>
      ))}
      {hidden > 0 && (
        <Button className="link-button" onPress={() => setShowAll(s => !s)}>
          {showAll ? `Hide the ${hidden} you can't run` : `Show ${hidden} more you can't run`}
        </Button>
      )}
    </section>
  );
}

function ActionItem({ action, control, status }: { action: Action; control: Control; status: ControlStatus }) {
  return (
    <Disclosure className="action">
      <Heading className="action-head">
        <Button slot="trigger" className="action-trigger">
          <span className="chevron" aria-hidden>
            ›
          </span>
          <span className="action-name">{action.name}</span>
          <span className="tag">{action.role}</span>
          {!action.allowed && <span className="tag bad">not for you</span>}
          <span className="action-desc muted">{action.description}</span>
        </Button>
      </Heading>
      <DisclosurePanel>
        <ActionForm action={action} control={control} status={status} />
      </DisclosurePanel>
    </Disclosure>
  );
}

function ActionForm({ action, control, status }: { action: Action; control: Control; status: ControlStatus }) {
  const fields = useMemo(() => fieldsOf(action.args), [action.args]);
  const [values, setValues] = useState<Values>(() => initialValues(fields));
  const [errors, setErrors] = useState<Record<string, string>>({});
  const [asPlayer, setAsPlayer] = useState<string>(status.linked_players[0] ?? '');
  const [busy, setBusy] = useState(false);
  const [last, setLast] = useState<RequestEntry>();
  const admin = atLeast(status.principal.role, 'admin');

  const submit = async () => {
    const built = buildArgs(fields, values);
    const playerError = action.as_player && !asPlayer.trim() ? 'pick a player' : undefined;
    if (!built.ok || playerError) {
      setErrors({ ...(built.ok ? {} : built.errors), ...(playerError ? { as_player: playerError } : {}) });
      return;
    }
    setErrors({});
    setBusy(true);
    try {
      setLast(
        await control.run(action.name, {
          args: built.args,
          ...(action.as_player ? { as_player: asPlayer.trim() } : {}),
        }),
      );
    } finally {
      setBusy(false);
    }
  };

  // The latest state of the last request (its result may arrive on the stream later).
  const current = last && (control.activity.find(e => e.key === last.key) ?? last);

  return (
    <form
      className="action-form"
      onSubmit={e => {
        e.preventDefault();
        void submit();
      }}
    >
      {action.rate && (
        <p className="help">
          Limit: {action.rate.per_minute}/min, bursts of {action.rate.burst}
        </p>
      )}
      {fields.map(spec => (
        <ArgField
          key={spec.name}
          spec={spec}
          value={values[spec.name]}
          error={errors[spec.name]}
          onChange={v => setValues(prev => ({ ...prev, [spec.name]: v }))}
        />
      ))}
      {action.as_player &&
        (admin || status.linked_players.length === 0 ? (
          <TextInput
            label="As player"
            required
            value={asPlayer}
            onChange={setAsPlayer}
            error={errors.as_player}
            description={
              admin
                ? 'Admins may act as any player'
                : 'Link a player first: run fctl.link_offer, then the player claims it in game'
            }
          />
        ) : (
          <Chips
            label="As player"
            required
            values={status.linked_players}
            value={asPlayer || null}
            onChange={v => setAsPlayer((v as string | null) ?? '')}
            error={errors.as_player}
          />
        ))}
      <div className="row">
        <Button type="submit" className="button primary" isDisabled={busy || !action.allowed}>
          {busy ? 'Sending…' : 'Run'}
        </Button>
        {current && current.type === 'request' && <RequestSummary entry={current} />}
      </div>
    </form>
  );
}
