import { describe, expect, it } from 'vitest';
import { pivot, START } from '../testing/reportBuilder.ts';
import { errorsOf, ordered, problemAt, repaired, spotOf } from './problems.ts';
import type { Problem, Report } from './types.ts';

const report = {
  ...START,
  parameters: [{ key: 'period', type: 'dateRange', label: 'Period' }],
  layout: {
    nodes: [
      {
        kind: 'component',
        id: 'card',
        type: 'kn.card',
        componentVersion: '2.2.0',
        props: {},
        slots: { children: [pivot('inner', 'orders')] },
      },
    ],
  },
} as unknown as Report;

const problem = (pointer: string, severity: Problem['severity']): Problem =>
  ({ code: 'X', pointer, detail: pointer, severity }) as Problem;

describe('where a problem shows', () => {
  it.each([
    ['/datasets/0/values/0/field', { kind: 'chip', dataset: 'orders', shelf: 'values', index: 0 }],
    ['/datasets/0/filter/all/0/value', { kind: 'filter', dataset: 'orders' }],
    ['/datasets/0/compare', { kind: 'dataset', dataset: 'orders' }],
    ['/parameters/0/default', { kind: 'parameter', parameter: 'period' }],
    ['/layout/nodes/0/slots/children/0/props/source', { kind: 'block', block: 'inner' }],
    ['/layout/nodes/0/props', { kind: 'block', block: 'card' }],
    ['/schemaVersion', { kind: 'report' }],
    ['/datasets/7', { kind: 'report' }],
  ])('%s', (pointer, spot) => {
    expect(spotOf(report, pointer)).toEqual(spot);
  });

  it('errors come first', () => {
    const all = [
      problem('/datasets/0/values/0', 'notice'),
      problem('/a', 'warning'),
      problem('/datasets/0/values/0/fn', 'error'),
    ];
    expect(ordered(all).map(({ severity }) => severity)).toEqual(['error', 'warning', 'notice']);
    expect(errorsOf(all)).toHaveLength(1);
    const spot = spotOf(report, '/datasets/0/values/0');
    expect(problemAt(report, all, spot)?.severity).toBe('error');
  });
});

describe('a way out (R19)', () => {
  it('does its edits on a copy', () => {
    const next = repaired(report, {
      label: 'Group by month',
      edits: [
        { op: 'replace', path: '/datasets/0/columns/0/bucket', value: 'month' },
        { op: 'add', path: '/datasets/0/values/-', value: { key: 'n', fn: 'count' } },
        { op: 'add', path: '/datasets/0/values/0', value: { key: 'm', fn: 'count' } },
        { op: 'add', path: '/datasets/0/limit', value: { rows: 10 } },
      ],
    });
    const dataset = next?.datasets[0] as unknown as Record<string, { key: string }[]>;
    expect(dataset.columns?.[0]).toMatchObject({ bucket: 'month' });
    expect(dataset.values?.map(({ key }) => key)).toEqual(['m', 'amount', 'n']);
    expect(dataset.limit).toEqual({ rows: 10 });
    expect(START.datasets[0]).not.toHaveProperty('limit');
  });

  it.each(['/datasets/4/values', '/datasets/0/rows/9', '/datasets/0/nothing/here', '/datasets/0/values/x'])(
    'that does not fit any more is none: %s',
    (path) => {
      expect(repaired(report, { label: '', edits: [{ op: 'replace', path, value: 1 }] })).toBeNull();
    },
  );
});
