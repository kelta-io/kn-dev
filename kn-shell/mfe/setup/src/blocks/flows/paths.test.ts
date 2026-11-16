import { describe, expect, it } from 'vitest';
import type { Tool } from './parameters.ts';
import { matching, suggestions } from './paths.ts';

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
        '$.record.name',
        '$.trigger.type',
        '$.run.id',
        '$.sum',
        '$.sum.total',
      ]),
    );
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
