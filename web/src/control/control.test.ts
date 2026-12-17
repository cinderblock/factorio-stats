import { describe, expect, test } from 'bun:test';
import { ControlError, type ArgsSchema } from './api.ts';
import { buildArgs, fieldsOf, groupOf, initialValues, label } from './args.ts';
import { outcome } from './Activity.tsx';
import { SseParser } from './sse.ts';

describe('SseParser', () => {
  test('parses events split across chunks', () => {
    const p = new SseParser();
    expect(p.push('event: status\ndata: {"running"')).toEqual([]);
    expect(p.push(':true}\n\n: keep-alive\n\nevent: lagged\r\ndata: 3\r\n\r\n')).toEqual([
      { event: 'status', data: '{"running":true}' },
      { event: 'lagged', data: '3' },
    ]);
  });

  test('joins multi-line data and waits on a trailing CR', () => {
    const p = new SseParser();
    expect(p.push('data: a\ndata: b\r')).toEqual([]);
    expect(p.push('\n\r\n')).toEqual([{ event: 'message', data: 'a\nb' }]);
  });
});

// As daemon/src/control/schema.rs builds them.
const schema: ArgsSchema = {
  properties: {
    count: { type: 'integer', minimum: 1, maximum: 50, default: 5, 'x-fctl-type': 'integer' },
    kind: { enum: ['small', 'medium', 'big'], 'x-fctl-type': 'enum' },
    position: {
      type: 'object',
      properties: { x: { type: 'number' }, y: { type: 'number' } },
      required: ['x', 'y'],
      'x-fctl-type': 'position',
    },
    surface: { type: ['string', 'integer'], 'x-fctl-type': 'surface' },
    text: { type: 'string', maxLength: 10, 'x-fctl-type': 'string' },
    data: { 'x-fctl-type': 'json' },
    signal: { type: 'object', 'x-fctl-type': 'signal' },
  },
  required: ['text', 'position'],
};

describe('args', () => {
  const fields = fieldsOf(schema);

  test('required fields come first', () => {
    expect(fields.map(f => f.name)).toEqual(['position', 'text', 'count', 'data', 'kind', 'signal', 'surface']);
    expect(fields[2]!.field).toEqual({ kind: 'number', integer: true, min: 1, max: 50 });
    expect(fields[4]!.field).toEqual({ kind: 'enum', values: ['small', 'medium', 'big'] });
  });

  test('builds args, leaving empty optional fields out', () => {
    const values = { ...initialValues(fields), position: { x: 1, y: -2.5 }, text: 'hi', surface: '2' };
    expect(buildArgs(fields, values)).toEqual({
      ok: true,
      args: { position: { x: 1, y: -2.5 }, text: 'hi', count: 5, surface: 2 },
    });
    const more = {
      ...values,
      surface: 'nauvis',
      kind: 'big',
      data: '{"a":[1]}',
      signal: { type: 'virtual', name: ' signal-A ', quality: '' },
    };
    expect(buildArgs(fields, more)).toEqual({
      ok: true,
      args: {
        position: { x: 1, y: -2.5 },
        text: 'hi',
        count: 5,
        surface: 'nauvis',
        kind: 'big',
        data: { a: [1] },
        signal: { type: 'virtual', name: 'signal-A' },
      },
    });
  });

  test('reports a message per bad field', () => {
    const values = { ...initialValues(fields), position: { x: 1, y: NaN }, text: 'far too long', count: 51, data: '{' };
    expect(buildArgs(fields, values)).toEqual({
      ok: false,
      errors: {
        position: 'needs both x and y',
        text: 'at most 10 characters',
        count: 'at most 50',
        data: 'not valid JSON',
      },
    });
    expect(buildArgs(fields, initialValues(fields))).toEqual({
      ok: false,
      errors: { position: 'required', text: 'required' },
    });
  });

  test('labels and groups', () => {
    expect(label('max_length')).toBe('Max length');
    expect(groupOf('fctl-chaos.attack')).toBe('fctl-chaos');
    expect(groupOf('solo')).toBe('solo');
  });
});

describe('outcome', () => {
  const base = { type: 'request' as const, key: 'k', at: 0, action: 'fctl.ping' };

  test('daemon refusals, acks and results', () => {
    expect(outcome({ ...base, error: new ControlError(429, 'rate_limited', 'slow down') })).toEqual({
      tone: 'bad',
      label: 'rate_limited',
      detail: 'slow down',
    });
    expect(outcome(base).tone).toBe('pending');
    expect(outcome({ ...base, ack: { id: 'a', status: 'queued' } })).toEqual({ tone: 'pending', label: 'queued' });
    expect(outcome({ ...base, ack: { id: 'a', status: 'rejected', code: 'disabled_in_game', error: 'off' } })).toEqual({
      tone: 'bad',
      label: 'disabled_in_game',
      detail: 'off',
    });
    expect(outcome({ ...base, ack: { id: 'a', status: 'done', result: { tick: 5 } } })).toEqual({
      tone: 'good',
      label: 'done',
      detail: '{"tick":5}',
    });
    expect(outcome({ ...base, ack: { id: 'a', status: 'queued' }, result: { ok: false, error: 'boom' } })).toEqual({
      tone: 'bad',
      label: 'failed',
      detail: 'boom',
    });
  });
});
