// Turn an action's argument schema into form fields, and form values back into `args`. The mod validates
// everything again (game objects only exist there); this catches the obvious mistakes before a round trip.

import type { ArgsSchema, ParamSchema } from './api.ts';

export const SIGNAL_TYPES = [
  'item',
  'fluid',
  'virtual',
  'entity',
  'recipe',
  'space-location',
  'asteroid-chunk',
  'quality',
];

export type Field =
  | { kind: 'text'; multiline: boolean; maxLength?: number }
  | { kind: 'number'; integer: boolean; min?: number; max?: number }
  | { kind: 'boolean' }
  | { kind: 'enum'; values: unknown[] }
  | { kind: 'position' }
  | { kind: 'signal' }
  /** A surface, player or force: a name, or an index. */
  | { kind: 'ref'; what: string }
  | { kind: 'json' };

export interface FieldSpec {
  name: string;
  label: string;
  description?: string;
  required: boolean;
  default?: unknown;
  field: Field;
}

export interface Position {
  x: number;
  y: number;
}

export interface SignalValue {
  type: string;
  name: string;
  quality: string;
}

/** Form state by field name: strings for text-like fields, numbers (NaN = empty), booleans, objects. */
export type Values = Record<string, unknown>;

export function label(name: string): string {
  const words = name.replace(/[_-]+/g, ' ').trim();
  return words.charAt(0).toUpperCase() + words.slice(1);
}

function fieldOf(schema: ParamSchema): Field {
  const t = schema['x-fctl-type'];
  switch (t) {
    case 'string':
      return {
        kind: 'text',
        multiline: schema.maxLength === undefined || schema.maxLength > 200,
        maxLength: schema.maxLength,
      };
    case 'integer':
    case 'number':
      return { kind: 'number', integer: t === 'integer', min: schema.minimum, max: schema.maximum };
    case 'boolean':
      return { kind: 'boolean' };
    case 'enum':
      return { kind: 'enum', values: schema.enum ?? [] };
    case 'position':
      return { kind: 'position' };
    case 'signal':
      return { kind: 'signal' };
    case 'surface':
    case 'player':
    case 'force':
      return { kind: 'ref', what: t };
    case 'entity-prototype':
    case 'item':
      return { kind: 'text', multiline: false };
    default:
      return { kind: 'json' };
  }
}

/** Form fields for an action: required ones first, then by name. */
export function fieldsOf(schema: ArgsSchema): FieldSpec[] {
  const required = new Set(schema.required);
  return Object.entries(schema.properties)
    .map(([name, s]) => ({
      name,
      label: label(name),
      description: s.description,
      required: required.has(name),
      default: s.default,
      field: fieldOf(s),
    }))
    .sort((a, b) => Number(b.required) - Number(a.required) || a.name.localeCompare(b.name));
}

function initial(spec: FieldSpec): unknown {
  const d = spec.default;
  switch (spec.field.kind) {
    case 'number':
      return typeof d === 'number' ? d : NaN;
    case 'boolean':
      return typeof d === 'boolean' ? d : false;
    case 'enum':
      return d ?? null;
    case 'position': {
      const p = d as Partial<Position> | undefined;
      return { x: p?.x ?? NaN, y: p?.y ?? NaN };
    }
    case 'signal': {
      const s = d as Partial<SignalValue> | undefined;
      return { type: s?.type ?? 'item', name: s?.name ?? '', quality: s?.quality ?? '' };
    }
    case 'json':
      return d === undefined ? '' : JSON.stringify(d);
    default:
      return d === undefined ? '' : String(d);
  }
}

export function initialValues(fields: FieldSpec[]): Values {
  return Object.fromEntries(fields.map(f => [f.name, initial(f)]));
}

const MISSING = Symbol('missing');

class FieldError extends Error {}

/** One field's argument, or `MISSING` when left empty. Throws a FieldError when invalid. */
function argOf(spec: FieldSpec, value: unknown): unknown {
  const f = spec.field;
  switch (f.kind) {
    case 'text': {
      const s = value as string;
      if (s === '') return MISSING;
      if (f.maxLength !== undefined && s.length > f.maxLength)
        throw new FieldError(`at most ${f.maxLength} characters`);
      return s;
    }
    case 'ref': {
      const s = (value as string).trim();
      if (s === '') return MISSING;
      return /^\d+$/.test(s) ? Number(s) : s;
    }
    case 'number': {
      const n = value as number;
      if (Number.isNaN(n)) return MISSING;
      if (f.integer && !Number.isInteger(n)) throw new FieldError('must be a whole number');
      if (f.min !== undefined && n < f.min) throw new FieldError(`at least ${f.min}`);
      if (f.max !== undefined && n > f.max) throw new FieldError(`at most ${f.max}`);
      return n;
    }
    case 'boolean':
      return value as boolean;
    case 'enum':
      return value === null || value === undefined ? MISSING : value;
    case 'position': {
      const p = value as Position;
      if (Number.isNaN(p.x) && Number.isNaN(p.y)) return MISSING;
      if (Number.isNaN(p.x) || Number.isNaN(p.y)) throw new FieldError('needs both x and y');
      return { x: p.x, y: p.y };
    }
    case 'signal': {
      const s = value as SignalValue;
      if (s.name.trim() === '') return MISSING;
      const out: Record<string, string> = { type: s.type, name: s.name.trim() };
      if (s.quality.trim()) out.quality = s.quality.trim();
      return out;
    }
    case 'json': {
      const s = (value as string).trim();
      if (s === '') return MISSING;
      try {
        return JSON.parse(s) as unknown;
      } catch {
        throw new FieldError('not valid JSON');
      }
    }
  }
}

export type Built = { ok: true; args: Record<string, unknown> } | { ok: false; errors: Record<string, string> };

/** The `args` object for a submission, or an error per field. Empty optional fields are left out. */
export function buildArgs(fields: FieldSpec[], values: Values): Built {
  const args: Record<string, unknown> = {};
  const errors: Record<string, string> = {};
  for (const spec of fields) {
    try {
      const arg = argOf(spec, values[spec.name]);
      if (arg !== MISSING) args[spec.name] = arg;
      else if (spec.required) errors[spec.name] = 'required';
    } catch (e) {
      if (!(e instanceof FieldError)) throw e;
      errors[spec.name] = e.message;
    }
  }
  return Object.keys(errors).length ? { ok: false, errors } : { ok: true, args };
}

/** Group actions by the interface that registered them (`fctl.ping` → `fctl`). */
export function groupOf(action: string): string {
  const dot = action.indexOf('.');
  return dot < 0 ? action : action.slice(0, dot);
}
