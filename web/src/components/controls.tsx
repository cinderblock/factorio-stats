import {
  Button,
  ListBox,
  ListBoxItem,
  Popover,
  Select,
  SelectValue,
  ToggleButton,
  ToggleButtonGroup,
  type Key,
} from 'react-aria-components';

export type Option<T extends string> = { value: T; label: string };

/** Above this many options a choice becomes a dropdown; at or below, all options stay visible as chips. */
const MAX_INLINE = 5;

/** One choice among a few options, all visible: a row of toggle buttons, exactly one pressed. */
export function Segmented<T extends string>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  options: Option<T>[];
  onChange: (v: T) => void;
  label?: string;
}) {
  return (
    <ToggleButtonGroup
      className="segmented"
      aria-label={label}
      selectionMode="single"
      disallowEmptySelection
      selectedKeys={[value]}
      onSelectionChange={keys => {
        const [key] = keys;
        if (key !== undefined) onChange(key as T);
      }}
    >
      {options.map(o => (
        <ToggleButton key={o.value} id={o.value}>
          {o.label}
        </ToggleButton>
      ))}
    </ToggleButtonGroup>
  );
}

/** A dropdown for choices with too many options to show at once. */
export function Picker<T extends string>({
  value,
  options,
  onChange,
  label,
}: {
  value: T;
  options: Option<T>[];
  onChange: (v: T) => void;
  label: string;
}) {
  return (
    <Select
      className="picker"
      aria-label={label}
      selectedKey={value}
      onSelectionChange={(key: Key | null) => {
        if (key !== null) onChange(key as T);
      }}
    >
      <Button>
        <SelectValue />
        <span aria-hidden="true" className="chevron">
          ▾
        </span>
      </Button>
      <Popover className="picker-popover">
        <ListBox items={options.map(o => ({ id: o.value, label: o.label }))}>
          {o => <ListBoxItem id={o.id}>{o.label}</ListBoxItem>}
        </ListBox>
      </Popover>
    </Select>
  );
}

/** One choice: chips when there are only a few options, a dropdown when there are more. */
export function Choice<T extends string>(props: {
  value: T;
  options: Option<T>[];
  onChange: (v: T) => void;
  label: string;
}) {
  return props.options.length > MAX_INLINE ? <Picker {...props} /> : <Segmented {...props} />;
}
