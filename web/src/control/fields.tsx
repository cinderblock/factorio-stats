// Form controls for action arguments, built on React Aria so they are accessible without native widgets.

import {
  Button,
  ComboBox,
  FieldError,
  Group,
  Input,
  Label,
  ListBox,
  ListBoxItem,
  NumberField,
  Popover,
  Switch,
  Text,
  TextArea,
  TextField,
  ToggleButton,
  ToggleButtonGroup,
} from 'react-aria-components';
import { SIGNAL_TYPES, type FieldSpec, type Position, type SignalValue } from './args.ts';

interface Common {
  label: string;
  description?: string;
  error?: string;
  required?: boolean;
}

function Help({ description, error }: { description?: string; error?: string }) {
  return (
    <>
      {description && (
        <Text slot="description" className="help">
          {description}
        </Text>
      )}
      <FieldError className="field-error">{error}</FieldError>
    </>
  );
}

export function TextInput({
  label,
  description,
  error,
  required,
  value,
  onChange,
  multiline,
  maxLength,
  type,
  autoFocus,
}: Common & {
  value: string;
  onChange: (v: string) => void;
  multiline?: boolean;
  maxLength?: number;
  type?: 'text' | 'password';
  autoFocus?: boolean;
}) {
  return (
    <TextField
      className="field"
      value={value}
      onChange={onChange}
      isRequired={required}
      isInvalid={!!error}
      validationBehavior="aria"
      maxLength={maxLength}
      type={type}
      autoFocus={autoFocus}
    >
      <Label>{label}</Label>
      {multiline ? <TextArea rows={2} /> : <Input />}
      <Help description={description} error={error} />
    </TextField>
  );
}

export function NumberInput({
  label,
  description,
  error,
  required,
  value,
  onChange,
  min,
  max,
  integer,
}: Common & {
  value: number;
  onChange: (v: number) => void;
  min?: number;
  max?: number;
  integer?: boolean;
}) {
  return (
    <NumberField
      className="field"
      value={value}
      onChange={onChange}
      minValue={min}
      maxValue={max}
      isRequired={required}
      isInvalid={!!error}
      validationBehavior="aria"
      formatOptions={integer ? { maximumFractionDigits: 0, useGrouping: false } : { useGrouping: false }}
    >
      <Label>{label}</Label>
      <Group className="number">
        <Button slot="decrement">−</Button>
        <Input />
        <Button slot="increment">+</Button>
      </Group>
      <Help description={description} error={error} />
    </NumberField>
  );
}

/** One of a few values: inline chips. */
export function Chips({
  label,
  description,
  error,
  required,
  values,
  value,
  onChange,
  clearable = !required,
}: Common & { values: unknown[]; value: unknown; onChange: (v: unknown) => void; clearable?: boolean }) {
  const key = (v: unknown) => JSON.stringify(v);
  const selected = value === null || value === undefined ? [] : [key(value)];
  return (
    <div className="field" role="group" aria-label={label}>
      <span className="label">
        {label}
        {required && <span aria-hidden> *</span>}
      </span>
      <ToggleButtonGroup
        className="chips"
        aria-label={label}
        selectionMode="single"
        disallowEmptySelection={!clearable}
        selectedKeys={selected}
        onSelectionChange={keys => {
          const [k] = [...keys];
          onChange(k === undefined ? null : values.find(v => key(v) === k));
        }}
      >
        {values.map(v => (
          <ToggleButton key={key(v)} id={key(v)} className="chip">
            {String(v)}
          </ToggleButton>
        ))}
      </ToggleButtonGroup>
      {description && <span className="help">{description}</span>}
      {error && <span className="field-error">{error}</span>}
    </div>
  );
}

/** One of many values: a searchable list. */
export function Choice({
  label,
  description,
  error,
  required,
  values,
  value,
  onChange,
}: Common & { values: unknown[]; value: unknown; onChange: (v: unknown) => void }) {
  const items = values.map(v => ({ id: JSON.stringify(v), name: String(v), value: v }));
  return (
    <ComboBox
      className="field"
      items={items}
      selectedKey={value === null || value === undefined ? null : JSON.stringify(value)}
      onSelectionChange={k => onChange(k === null ? null : items.find(i => i.id === k)?.value)}
      isRequired={required}
      isInvalid={!!error}
      validationBehavior="aria"
    >
      <Label>{label}</Label>
      <Group className="combo">
        <Input />
        <Button aria-label="Show options">▾</Button>
      </Group>
      <Help description={description} error={error} />
      <Popover className="popover">
        <ListBox className="listbox">
          {(item: { name: string }) => <ListBoxItem className="option">{item.name}</ListBoxItem>}
        </ListBox>
      </Popover>
    </ComboBox>
  );
}

export function Toggle({
  label,
  description,
  value,
  onChange,
}: Common & { value: boolean; onChange: (v: boolean) => void }) {
  return (
    <div className="field">
      <Switch className="switch" isSelected={value} onChange={onChange}>
        <span className="track" aria-hidden />
        {label}
      </Switch>
      {description && <span className="help">{description}</span>}
    </div>
  );
}

/** A field for one action argument. */
export function ArgField({
  spec,
  value,
  onChange,
  error,
}: {
  spec: FieldSpec;
  value: unknown;
  onChange: (v: unknown) => void;
  error?: string;
}) {
  const common = { label: spec.label, description: spec.description, error, required: spec.required };
  const f = spec.field;
  switch (f.kind) {
    case 'text':
      return (
        <TextInput
          {...common}
          value={value as string}
          onChange={onChange}
          multiline={f.multiline}
          maxLength={f.maxLength}
        />
      );
    case 'ref':
      return (
        <TextInput
          {...common}
          description={spec.description ?? `${f.what} name or index`}
          value={value as string}
          onChange={onChange}
        />
      );
    case 'json':
      return (
        <TextInput
          {...common}
          description={spec.description ?? 'JSON'}
          value={value as string}
          onChange={onChange}
          multiline
        />
      );
    case 'number':
      return (
        <NumberInput
          {...common}
          value={value as number}
          onChange={onChange}
          min={f.min}
          max={f.max}
          integer={f.integer}
        />
      );
    case 'boolean':
      return <Toggle {...common} value={value as boolean} onChange={onChange} />;
    case 'enum':
      return f.values.length <= 5 ? (
        // A value with a default can't be cleared: empty would just mean the default.
        <Chips
          {...common}
          values={f.values}
          value={value}
          onChange={onChange}
          clearable={!spec.required && spec.default === undefined}
        />
      ) : (
        <Choice {...common} values={f.values} value={value} onChange={onChange} />
      );
    case 'position': {
      const p = value as Position;
      return (
        <fieldset className="field compound">
          <legend>
            {spec.label}
            {spec.required && <span aria-hidden> *</span>}
          </legend>
          <NumberInput label="x" value={p.x} onChange={x => onChange({ ...p, x })} />
          <NumberInput label="y" value={p.y} onChange={y => onChange({ ...p, y })} />
          {spec.description && <span className="help">{spec.description}</span>}
          {error && <span className="field-error">{error}</span>}
        </fieldset>
      );
    }
    case 'signal': {
      const s = value as SignalValue;
      return (
        <fieldset className="field compound">
          <legend>
            {spec.label}
            {spec.required && <span aria-hidden> *</span>}
          </legend>
          <SignalInputs value={s} onChange={onChange} />
          {spec.description && <span className="help">{spec.description}</span>}
          {error && <span className="field-error">{error}</span>}
        </fieldset>
      );
    }
  }
}

export function SignalInputs({ value, onChange }: { value: SignalValue; onChange: (v: SignalValue) => void }) {
  return (
    <>
      <Choice
        label="Type"
        values={SIGNAL_TYPES}
        value={value.type}
        onChange={t => onChange({ ...value, type: (t as string | null) ?? 'item' })}
      />
      <TextInput label="Name" value={value.name} onChange={name => onChange({ ...value, name })} />
      <TextInput label="Quality" value={value.quality} onChange={quality => onChange({ ...value, quality })} />
    </>
  );
}
