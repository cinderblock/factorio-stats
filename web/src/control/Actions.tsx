import { useMemo, useState } from 'react';
import { Button, Disclosure, DisclosurePanel, Heading, Input, SearchField } from 'react-aria-components';
import { ChevronRightIcon, CloseIcon, OptionPicker, SearchIcon, TerminalIcon } from '../components/ui.tsx';
import { atLeast, type Action, type ControlStatus } from './api.ts';
import { buildArgs, fieldsOf, groupOf, initialValues, type Values } from './args.ts';
import { ArgField, Chips, TextInput } from './fields.tsx';
import { RequestSummary } from './Activity.tsx';
import type { Control, RequestEntry } from './useControl.ts';

export function Actions({ control }: { control: Control }) {
  const { actions, status } = control;
  const [showAll, setShowAll] = useState(false);
  const [groupFilter, setGroupFilter] = useState<string>('all');
  const [query, setQuery] = useState('');

  const visible = useMemo(() => (actions ?? []).filter(a => showAll || a.allowed), [actions, showAll]);

  const allGroups = useMemo(() => {
    const names = new Set<string>();
    for (const a of visible) names.add(groupOf(a.name));
    return [...names].sort((a, b) => a.localeCompare(b));
  }, [visible]);

  const activeGroup = groupFilter !== 'all' && allGroups.includes(groupFilter) ? groupFilter : 'all';

  const groups = useMemo(() => {
    const q = query.trim().toLowerCase();
    const map = new Map<string, Action[]>();
    for (const a of [...visible].sort((x, y) => x.name.localeCompare(y.name))) {
      const g = groupOf(a.name);
      if (activeGroup !== 'all' && g !== activeGroup) continue;
      if (q && !a.name.toLowerCase().includes(q) && !a.description.toLowerCase().includes(q)) continue;
      map.set(g, [...(map.get(g) ?? []), a]);
    }
    return [...map];
  }, [visible, activeGroup, query]);

  if (!actions || !status) {
    return (
      <section className="panel actions" aria-labelledby="actions-title">
        <div className="panel-head">
          <h2 id="actions-title">
            <TerminalIcon />
            <span>Actions</span>
          </h2>
        </div>
        <p className="muted">Loading available actions…</p>
      </section>
    );
  }

  const hidden = actions.filter(a => !a.allowed).length;
  const allowedCount = actions.length - hidden;
  const groupOptions = [{ value: 'all', label: 'All mods' }, ...allGroups.map(g => ({ value: g, label: g }))];

  return (
    <section className="panel actions" aria-labelledby="actions-title">
      <div className="panel-head wrap">
        <div>
          <h2 id="actions-title">
            <TerminalIcon />
            <span>Actions</span>
          </h2>
          <p className="panel-sub">
            {allowedCount} {allowedCount === 1 ? 'action' : 'actions'} you can run
          </p>
        </div>
        {visible.length > 0 && (
          <SearchField className="inline-search" aria-label="Filter actions" value={query} onChange={setQuery}>
            <SearchIcon />
            <Input placeholder="Filter actions…" />
            {query && (
              <Button className="icon-clear" aria-label="Clear action filter" onPress={() => setQuery('')}>
                <CloseIcon />
              </Button>
            )}
          </SearchField>
        )}
      </div>

      {allGroups.length > 1 && (
        <div className="action-filters">
          <OptionPicker
            label="Filter by mod"
            compact
            value={activeGroup}
            options={groupOptions}
            onChange={setGroupFilter}
          />
        </div>
      )}

      {visible.length === 0 && (
        <div className="empty-state">
          <p className="muted">
            No actions are allowed for your current token. Ask a server admin for a higher role or an expanded action
            allowlist.
          </p>
        </div>
      )}

      {visible.length > 0 && groups.length === 0 && (
        <div className="empty-state">
          <p className="muted">No actions match your filter. Clear the filter or choose another mod.</p>
        </div>
      )}

      {groups.map(([group, list]) => (
        <div key={group} className="action-group">
          <div className="action-group-head">
            <h3>{group}</h3>
            <span className="group-count mono">{list.length}</span>
          </div>
          <div className="action-list">
            {list.map(a => (
              <ActionItem key={a.name} action={a} control={control} status={status} />
            ))}
          </div>
        </div>
      ))}

      {hidden > 0 && (
        <div className="actions-footer">
          <Button className="button subtle" onPress={() => setShowAll(s => !s)}>
            {showAll ? `Hide the ${hidden} you can't run` : `Show ${hidden} more you can't run`}
          </Button>
        </div>
      )}
    </section>
  );
}

function ActionItem({ action, control, status }: { action: Action; control: Control; status: ControlStatus }) {
  return (
    <Disclosure className={`action ${action.allowed ? '' : 'restricted'}`}>
      <Heading className="action-head">
        <Button slot="trigger" className="action-trigger">
          <span className="chevron" aria-hidden="true">
            <ChevronRightIcon />
          </span>
          <span className="action-summary">
            <span className="action-title-row">
              <span className="action-name mono">{action.name}</span>
              <span className={`role-badge ${action.role}`}>{action.role}</span>
              {action.as_player && <span className="tag">as player</span>}
              {!action.allowed && <span className="tag bad">not for you</span>}
            </span>
            {action.description && <span className="action-desc muted">{action.description}</span>}
          </span>
        </Button>
      </Heading>
      <DisclosurePanel className="action-panel">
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
    const playerError = action.as_player && !asPlayer.trim() ? 'Pick a player to act as.' : undefined;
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
        <p className="rate-note mono">
          Limit: {action.rate.per_minute}/min, burst of {action.rate.burst}
        </p>
      )}
      {fields.map(spec => (
        <ArgField
          key={spec.name}
          spec={spec}
          value={values[spec.name]}
          error={errors[spec.name]}
          onChange={v => {
            setValues(prev => ({ ...prev, [spec.name]: v }));
            if (errors[spec.name]) setErrors(prev => ({ ...prev, [spec.name]: '' }));
          }}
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
                ? 'Admins can act as any player on the server.'
                : 'Link a player first: run fctl.link_offer, then have the player claim the code in game.'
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
      <div className="form-actions">
        <Button type="submit" className="button primary" isDisabled={busy || !action.allowed}>
          {busy ? 'Sending…' : 'Run'}
        </Button>
        {!action.allowed && (
          <span className="muted small">Requires {action.role} role or explicit token allowlist.</span>
        )}
        {current && current.type === 'request' && <RequestSummary entry={current} showHint />}
      </div>
    </form>
  );
}
