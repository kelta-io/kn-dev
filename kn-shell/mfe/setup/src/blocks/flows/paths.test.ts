import { describe, expect, it } from 'vitest';
import type { Tool } from './parameters.ts';
import { matching, recordCollectionOf, suggestions } from './paths.ts';

const invoke: Tool = {
  key: 'flow.invoke',
  displayName: 'Run a flow',
  kind: 'core',
  inputSchema: { type: 'object', properties: { flow: { type: 'string' }, input: { type: 'object' } } },
  outputSchema: { type: 'object', properties: { total: { type: 'number' } } },
  retry: { maxRetries: 3 },
  timeoutSeconds: 30,
};

describe('paths', () => {
  it('record attributes', () => {
    // Spec p8/40 E13, R34: a record trigger's state holds the fields under `attributes`.
    const runState = { type: 'object', properties: { record: { type: 'object' } } };
    const trigger = { type: 'record', config: { collection: 'orders' } };
    expect(recordCollectionOf(trigger, runState)).toBe('orders');
    expect(recordCollectionOf({ type: 'record', config: {} }, runState)).toBeNull();
    expect(recordCollectionOf(trigger, { type: 'object', properties: {} })).toBeNull();
    const all = suggestions({
      definition: { startAt: 'Use', states: { Use: { type: 'pass', end: true } } },
      path: [],
      state: 'Use',
      inputSchema: null,
      runState,
      recordFields: ['total', 'due-on'],
      tools: [],
      flows: [],
    });
    expect(all).toEqual(
      expect.arrayContaining(['$.record', '$.record.id', '$.record.attributes.total', "$.record.attributes['due-on']"]),
    );
    expect(all).not.toContain('$.record.total');
  });

  it('suggestions come from the input, record, trigger, run and earlier results', () => {
    const definition = {
      startAt: 'Sum',
      states: {
        Sum: { type: 'task', tool: 'flow.invoke', resultPath: '$.sum', next: 'Use' },
        Use: { type: 'pass', end: true },
      },
    };
    const all = suggestions({
      definition,
      path: [],
      state: 'Use',
      inputSchema: { type: 'object', properties: { n: { type: 'number' } } },
      runState: {
        type: 'object',
        properties: { trigger: { type: 'object', properties: { type: { type: 'string' } } } },
      },
      recordFields: ['name'],
      tools: [invoke],
      flows: [],
    });
    expect(all).toEqual(
      expect.arrayContaining([
        '$.input',
        '$.input.n',
        '$.record.id',
        '$.record.attributes.name',
        '$.trigger.type',
        '$.run.id',
        '$.sum',
        '$.sum.total',
      ]),
    );
    expect(all).not.toContain('$.record.name');
    expect(all).not.toContain('$.item');
    const own = suggestions({
      definition,
      path: [],
      state: 'Sum',
      inputSchema: null,
      runState: null,
      recordFields: null,
      tools: [invoke],
      flows: [],
    });
    expect(own).not.toContain('$.sum');
    const item = suggestions({
      definition: {
        startAt: 'M',
        states: { M: { type: 'map', iterator: { startAt: 'I', states: { I: { type: 'succeed' } } } } },
      },
      path: ['states', 'M', 'iterator'],
      state: 'I',
      inputSchema: null,
      runState: null,
      recordFields: null,
      tools: [],
      flows: [],
    });
    expect(item.slice(0, 3)).toEqual(['$.item', '$.index', '$.context']);
    expect(matching(all, '$.input')).toEqual(['$.input.n']);
  });
});
