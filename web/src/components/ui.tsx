// Shared React Aria controls and original geometric industrial icons.

import {
  Button,
  ListBox,
  ListBoxItem,
  Popover,
  Select,
  SelectValue,
  ToggleButton,
  ToggleButtonGroup,
} from 'react-aria-components';
import { formatDateTime } from '../format.ts';

export interface Option<T extends string = string> {
  value: T;
  label: string;
}

/** Accessible single-selection segmented control built on React Aria. */
export function Segmented<T extends string>({
  label,
  value,
  options,
  onChange,
  compact = false,
}: {
  label: string;
  value: T;
  options: Option<T>[];
  onChange: (v: T) => void;
  compact?: boolean;
}) {
  return (
    <ToggleButtonGroup
      className={compact ? 'segmented compact' : 'segmented'}
      aria-label={label}
      selectionMode="single"
      disallowEmptySelection
      selectedKeys={[value]}
      onSelectionChange={keys => {
        const [k] = [...keys];
        if (k !== undefined) onChange(String(k) as T);
      }}
    >
      {options.map(o => (
        <ToggleButton key={o.value} id={o.value} className="seg-btn">
          {o.label}
        </ToggleButton>
      ))}
    </ToggleButtonGroup>
  );
}

/**
 * Picks one option from a set: renders inline segmented chips for small sets (<= 5),
 * or an accessible React Aria Select dropdown for larger sets. Never uses native `<select>`.
 */
export function OptionPicker<T extends string>({
  label,
  value,
  options,
  onChange,
  compact = false,
}: {
  label: string;
  value: T;
  options: Option<T>[];
  onChange: (v: T) => void;
  compact?: boolean;
}) {
  if (options.length <= 5) {
    return <Segmented label={label} value={value} options={options} onChange={onChange} compact={compact} />;
  }
  return (
    <Select
      className="picker"
      aria-label={label}
      selectedKey={value}
      onSelectionChange={k => {
        if (k !== null) onChange(String(k) as T);
      }}
    >
      <Button className="picker-trigger">
        <SelectValue />
        <ChevronDownIcon />
      </Button>
      <Popover className="popover">
        <ListBox className="listbox" items={options.map(o => ({ id: o.value, name: o.label }))}>
          {item => <ListBoxItem className="option">{item.name}</ListBoxItem>}
        </ListBox>
      </Popover>
    </Select>
  );
}

/** Wall-clock timestamp in local 12-hour format with zone, toggling to UTC in one tap. */
export function TimeButton({
  ms,
  utc,
  onToggleUtc,
  nowMs,
  alwaysDate = false,
}: {
  ms: number;
  utc: boolean;
  onToggleUtc: () => void;
  nowMs?: number;
  alwaysDate?: boolean;
}) {
  return (
    <Button
      className="time-btn"
      onPress={onToggleUtc}
      aria-label={utc ? 'Showing UTC time. Switch to local time.' : 'Showing local time. Switch to UTC.'}
    >
      {formatDateTime(ms, utc, nowMs, alwaysDate)}
    </Button>
  );
}

/** Compact Local / UTC toggle pill placed in headers that display timestamps. */
export function ZoneToggle({ utc, onChange }: { utc: boolean; onChange: (utc: boolean) => void }) {
  return (
    <Segmented
      label="Time zone"
      compact
      value={utc ? 'utc' : 'local'}
      options={[
        { value: 'local', label: 'Local' },
        { value: 'utc', label: 'UTC' },
      ]}
      onChange={v => onChange(v === 'utc')}
    />
  );
}

const iconProps = {
  width: 16,
  height: 16,
  viewBox: '0 0 16 16',
  fill: 'none',
  stroke: 'currentColor',
  strokeWidth: 1.6,
  strokeLinecap: 'round' as const,
  strokeLinejoin: 'round' as const,
  'aria-hidden': true as const,
  className: 'icon',
};

/** Original geometric hex-telemetry mark. */
export function BrandMark() {
  return (
    <svg width="24" height="24" viewBox="0 0 24 24" fill="none" aria-hidden="true" className="brand-mark">
      <polygon
        points="12,2 21,7 21,17 12,22 3,17 3,7"
        stroke="currentColor"
        strokeWidth="1.75"
        fill="currentColor"
        fillOpacity="0.12"
      />
      <circle cx="12" cy="12" r="3.2" stroke="currentColor" strokeWidth="1.75" />
      <path
        d="M12 5.2V8.5M12 15.5V18.8M5.8 8.7L8.8 10.3M15.2 13.7L18.2 15.3M18.2 8.7L15.2 10.3M8.8 13.7L5.8 15.3"
        stroke="currentColor"
        strokeWidth="1.5"
        strokeLinecap="round"
      />
    </svg>
  );
}

export function ChartIcon() {
  return (
    <svg {...iconProps}>
      <path d="M2.5 13.5H13.5" />
      <path d="M3.5 10.5L6.5 7.2L9.2 9.4L13 4.5" />
    </svg>
  );
}

export function SlidersIcon() {
  return (
    <svg {...iconProps}>
      <path d="M2.5 4.5H13.5M2.5 8H13.5M2.5 11.5H13.5" />
      <circle cx="5.5" cy="4.5" r="1.4" fill="var(--bg)" />
      <circle cx="10.5" cy="8" r="1.4" fill="var(--bg)" />
      <circle cx="6.5" cy="11.5" r="1.4" fill="var(--bg)" />
    </svg>
  );
}

export function UsersIcon() {
  return (
    <svg {...iconProps}>
      <circle cx="6" cy="5.5" r="2.2" />
      <path d="M2.2 13C2.6 10.7 4.1 9.5 6 9.5C7.9 9.5 9.4 10.7 9.8 13" />
      <circle cx="11" cy="6.2" r="1.6" />
      <path d="M11.2 9.8C12.5 10 13.5 11 13.8 12.8" />
    </svg>
  );
}

export function GlobeIcon() {
  return (
    <svg {...iconProps}>
      <circle cx="8" cy="8" r="5.5" />
      <path d="M2.8 8H13.2M8 2.5C9.7 4.2 10.3 6 10.3 8C10.3 10 9.7 11.8 8 13.5C6.3 11.8 5.7 10 5.7 8C5.7 6 6.3 4.2 8 2.5Z" />
    </svg>
  );
}

export function FlaskIcon() {
  return (
    <svg {...iconProps}>
      <path d="M6 2.5H10M6.8 2.5V6.2L3.6 11.8C3.2 12.5 3.7 13.5 4.6 13.5H11.4C12.3 13.5 12.8 12.5 12.4 11.8L9.2 6.2V2.5" />
      <path d="M5 10.5H11" />
    </svg>
  );
}

export function RocketIcon() {
  return (
    <svg {...iconProps}>
      <path d="M9.8 2.5C11.8 2.6 13.4 4.2 13.5 6.2C11.9 7.8 10.1 9.4 7.7 10.6L5.4 8.3C6.6 5.9 8.2 4.1 9.8 2.5Z" />
      <path d="M5.4 8.3L3.1 8.8L4.4 11.6L7.2 12.9L7.7 10.6" />
      <path d="M3 13L4.8 11.2" />
    </svg>
  );
}

export function PulseIcon() {
  return (
    <svg {...iconProps}>
      <path d="M2 8.5H4.8L6.5 4.2L9.3 12L11 8.5H14" />
    </svg>
  );
}

export function SignalIcon() {
  return (
    <svg {...iconProps}>
      <rect x="2.5" y="3" width="11" height="10" rx="1.8" />
      <path d="M5.5 6.5H10.5M5.5 9.5H8.5" />
      <circle cx="10.6" cy="9.5" r="0.8" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function TerminalIcon() {
  return (
    <svg {...iconProps}>
      <path d="M3 4.5L6.8 8L3 11.5" />
      <path d="M8.5 11.5H13.5" />
    </svg>
  );
}

export function KeyIcon() {
  return (
    <svg {...iconProps}>
      <circle cx="5.5" cy="8" r="2.7" />
      <path d="M8.2 8H13.8M11.5 8V10.3M13.5 8V9.8" />
    </svg>
  );
}

export function ShieldAlertIcon() {
  return (
    <svg {...iconProps}>
      <path d="M8 2.2L13 4.2V7.8C13 10.8 10.9 12.9 8 13.8C5.1 12.9 3 10.8 3 7.8V4.2L8 2.2Z" />
      <path d="M8 5.6V8.6" />
      <circle cx="8" cy="10.7" r="0.7" fill="currentColor" stroke="none" />
    </svg>
  );
}

export function SearchIcon() {
  return (
    <svg {...iconProps}>
      <circle cx="7.2" cy="7.2" r="4.2" />
      <path d="M10.5 10.5L13.5 13.5" />
    </svg>
  );
}

export function ChevronDownIcon() {
  return (
    <svg {...iconProps}>
      <path d="M4.5 6.2L8 9.8L11.5 6.2" />
    </svg>
  );
}

export function ChevronRightIcon() {
  return (
    <svg {...iconProps}>
      <path d="M6.2 4.5L9.8 8L6.2 11.5" />
    </svg>
  );
}

export function CloseIcon() {
  return (
    <svg {...iconProps}>
      <path d="M4.2 4.2L11.8 11.8M11.8 4.2L4.2 11.8" />
    </svg>
  );
}

export function PlusIcon() {
  return (
    <svg {...iconProps}>
      <path d="M8 3.2V12.8M3.2 8H12.8" />
    </svg>
  );
}

export function TrashIcon() {
  return (
    <svg {...iconProps}>
      <path d="M3.2 4.5H12.8M6 4.5V3.2H10V4.5M4.8 4.5L5.3 12.8H10.7L11.2 4.5" />
    </svg>
  );
}

export function EyeIcon() {
  return (
    <svg {...iconProps}>
      <path d="M2 8C3.6 5.2 5.6 4 8 4C10.4 4 12.4 5.2 14 8C12.4 10.8 10.4 12 8 12C5.6 12 3.6 10.8 2 8Z" />
      <circle cx="8" cy="8" r="1.8" />
    </svg>
  );
}

export function EyeOffIcon() {
  return (
    <svg {...iconProps}>
      <path d="M2.5 2.5L13.5 13.5" />
      <path d="M5.2 4.7C6.1 4.2 7 4 8 4C10.4 4 12.4 5.2 14 8C13.4 9.1 12.6 10 11.7 10.7" />
      <path d="M9.6 11.7C9.1 11.9 8.5 12 8 12C5.6 12 3.6 10.8 2 8C2.6 6.9 3.4 6 4.2 5.4" />
    </svg>
  );
}
