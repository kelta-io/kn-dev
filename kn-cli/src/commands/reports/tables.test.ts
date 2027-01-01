import { describe, expect, it } from 'vitest';

import { groupTable } from '../../testing/reports.ts';
import { type Dataset, remarks, tables } from './tables.ts';

function table(extra: Record<string, unknown>): Dataset {
  return groupTable(extra) as unknown as Dataset;
}

describe('a result as text (kn-dev spec p11/07 R21)', () => {
  it('columns across, subtotals, periods and a comparison', () => {
    const crossed = table({
      rowKeys: [{ label: 'Region' }, { label: 'Month', bucket: 'month' }],
      columnKeys: [{ label: 'Quarter', bucket: 'quarter' }],
      values: [{ label: 'Deals' }],
      rows: [
        { kind: 'group', keys: [{ state: 'noAccess' }, { value: '2026-04-01T00:00:00+02:00' }] },
        { kind: 'subtotal', keys: [{ state: 'noAccess' }] },
        { kind: 'total', keys: [] },
      ],
      columns: [
        { kind: 'group', keys: [{ value: '2026-04-01' }] },
        { kind: 'total', keys: [] },
      ],
      cells: [
        [[{ value: '1', previous: '2' }], [{ value: '3' }]],
        [[null], [{ value: '4' }]],
        [[{ value: '5' }], [{ value: '6' }]],
      ],
    });
    expect(tables([crossed])).toBe(
      [
        'Region\tMonth\t2026-Q2 / Deals\t2026-Q2 / Deals (before)\tTotal / Deals\tTotal / Deals (before)',
        'no access\t2026-04\t1\t2\t3\t-',
        'no access\tSubtotal\t-\t-\t4\t-',
        'Total\t\t5\t-\t6\t-',
      ].join('\n'),
    );
  });

  it('figures with no groups are one line, and no tab or newline of a value breaks it', () => {
    const one = table({
      rowKeys: [],
      values: [{ label: 'A\tB' }, { label: 'C' }],
      rows: [{ kind: 'total', keys: [] }],
      cells: [[[{ value: 'x\ny' }, { value: ['p', 'q'] }]]],
    });
    expect(tables([one])).toBe('A B\tC\nx y\tp, q');
  });

  it('several tables have titles; records and an empty one', () => {
    const records = {
      key: 'list',
      kind: 'records',
      status: 'ok',
      fields: [{ label: 'Name' }, { label: 'Year', bucket: 'year' }, { label: 'Won' }],
      rows: [{ id: 'r1', cells: [{ value: 'Acme' }, { value: '2026-01-01' }, { value: true }] }],
      more: true,
      hidden: { rows: 0, columns: 2, values: 0 },
      notes: ['RELATED_RECORDS_NOT_ALL_READABLE', 'SOMETHING_NEW'],
    } as unknown as Dataset;
    const empty = table({ rows: [], cells: [], totalsCoverAll: true });
    expect(tables([records, empty])).toBe('list\nName\tYear\tWon\nAcme\t2026\ttrue\n\nWon by region\nno rows');
    expect(remarks([records, empty])).toEqual([
      'note: list: fields you cannot read are left out (2)',
      'note: list: a filter reads related records, and you can open only some of them',
      'note: list: SOMETHING_NEW',
      'note: list: there are more records than shown',
      'note: Won by region: some groups are not shown, and the totals count them too',
    ]);
  });

  it('why a data set is not shown', () => {
    const stopped = (status: string, extra = {}) =>
      remarks([{ key: 'k', kind: 'groups', status, ...extra } as unknown as Dataset])[0];
    expect(stopped('refused', { hint: 'Leave it out.' })).toContain('a field you cannot read. Leave it out.');
    expect(stopped('timedOut')).toContain('took too long');
    expect(stopped('tooLarge')).toContain('than the limit');
    expect(stopped('later')).toContain('did not run (later)');
  });
});
