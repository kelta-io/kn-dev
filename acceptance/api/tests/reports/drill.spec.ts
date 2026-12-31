/**
 * P11.02 — the records behind a figure (kn-dev spec specs/p11/02-reports-and-sharing.md §6, R30, R31).
 * The one promise: the list holds exactly the records the figure counted.
 *
 * Fixture (this file's own, prefix `<p>`): `<p>_accounts` name, region; `<p>_deals` title, stage,
 * days INTEGER, account LOOKUP, seven records with an empty stage and an empty account among them.
 */
import { expect, test } from '@playwright/test';

import { call, createNamedCollection, createRecord, deleteCollection, gateOnRecordSlices, idsOf, isRecord, resourceOf, setDisplayField, show, targetOf, tenantA, uniqueName, type UserCollection } from '../../support/records';
import { definitionOf, listOf, type Json } from '../../support/reports';
import { codeOf, postDrill, ranLive, removeReports, saveReport } from '../../support/saved-reports';
import { forSlice } from '../../support/slices';

test.describe('P11.02 drill through', forSlice('p11/02'), () => {
  gateOnRecordSlices();

  const p = uniqueName('acc_p1102d');
  const [accounts, deals] = [`${p}_accounts`, `${p}_deals`];
  const made: UserCollection[] = [];

  test.beforeAll(async ({ request }) => {
    test.setTimeout(300_000);
    const account = await createNamedCollection(request, tenantA, accounts, [{ name: 'name', type: 'STRING' }, { name: 'region', type: 'STRING' }]);
    made.push(account);
    await setDisplayField(request, tenantA, account, 'name');
    made.push(await createNamedCollection(request, tenantA, deals, [
      { name: 'title', type: 'STRING' }, { name: 'stage', type: 'STRING' }, { name: 'days', type: 'INTEGER' },
      { name: 'account', type: 'LOOKUP', relationshipName: 'Account', relationships: targetOf(account.id) },
    ]));
    const [north, south] = [
      await createRecord(request, tenantA, accounts, { name: 'North one', region: 'north' }),
      await createRecord(request, tenantA, accounts, { name: 'South one', region: 'south' }),
    ];
    const to = (id: string) => ({ account: { data: { type: accounts, id } } });
    for (const [title, stage, days, at] of [
      ['a', 'won', 5, north.id], ['b', 'won', 15, north.id], ['c', 'lost', 25, north.id],
      ['d', 'won', 35, south.id], ['e', 'open', 5, south.id], ['f', undefined, 15, south.id], ['g', 'open', 25, undefined],
    ] as const) {
      await createRecord(request, tenantA, deals, { title, days, ...(stage === undefined ? {} : { stage }) }, at === undefined ? undefined : to(at));
    }
  });

  test.afterAll(async ({ request }) => {
    await removeReports(request, [tenantA], p);
    for (const target of made.reverse()) await deleteCollection(request, tenantA, target);
  });

  const values = [
    { key: 'n', fn: 'count' },
    { key: 'won', fn: 'count', filter: { all: [{ field: 'stage', op: 'eq', value: 'won' }] } },
  ];

  test('every kind of cell matches its figure', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Cells`, definitionOf([
      { key: 'regions', collection: deals, rows: [{ key: 'region', field: 'account.region' }], columns: [{ key: 'stage', field: 'stage' }], values, totals: ['rows', 'columns'] },
      { key: 'bands', collection: deals, rows: [{ key: 'band', field: 'days', bucket: { edges: [0, 10, 20] } }], values, sort: [{ by: 'n', dir: 'desc' }], totals: ['rows'] },
      { key: 'top', collection: deals, rows: [{ key: 'account', field: 'account' }], values, sort: [{ by: 'n', dir: 'desc' }], limit: { rows: 1, other: true }, totals: ['rows'] },
    ]));
    const kinds = new Set<string>();
    for (const served of await ranLive(request, tenantA, report.id)) {
      expect(served.status, JSON.stringify(served)).toBe('ok');
      const cells = served.cells as unknown[][][];
      const columns = listOf(served.columns);
      for (const [r, row] of listOf(served.rows).entries()) {
        for (const [c, column] of columns.entries()) {
          for (const [v, value] of values.entries()) {
            const cell = cells[r][c][v];
            const figure = isRecord(cell) ? Number(cell.value) : 0;
            const drill = await postDrill(request, tenantA, report.id, {
              dataset: served.key, value: value.key,
              row: { kind: row.kind, keys: row.keys },
              ...(served.key === 'regions' ? { column: { kind: column.kind, keys: column.keys } } : {}),
            });
            const what = `${String(served.key)} ${JSON.stringify(row)} ${JSON.stringify(column)} ${value.key}`;
            expect(drill.status, `${what}: ${show(drill)}`).toBe(201);
            const { records } = resourceOf(drill).attributes as { records: Json };
            expect((records.rows as unknown[]).length, what).toBe(figure);
            if (listOf(row.keys).some((key) => key.value === null)) kinds.add('empty');
            kinds.add(String(row.kind));
          }
        }
      }
    }
    expect([...kinds]).toEqual(expect.arrayContaining(['group', 'total', 'other', 'empty']));
    const wrong = await postDrill(request, tenantA, report.id, { dataset: 'regions', row: { kind: 'group', keys: [] } });
    expect([wrong.status, codeOf(wrong)], show(wrong)).toEqual([400, 'reportCell']);
  });

  test('open as a list', async ({ request }) => {
    const report = await saveReport(request, tenantA, `${p} Lists`, definitionOf([
      { key: 'stages', collection: deals, rows: [{ key: 'stage', field: 'stage' }], values, totals: ['rows'] },
      { key: 'regions', collection: deals, rows: [{ key: 'region', field: 'account.region' }], values },
    ]));
    const [stages, regions] = await ranLive(request, tenantA, report.id);
    const won = listOf(stages.rows).find((row) => listOf(row.keys)[0]?.value === 'won') as Json;
    const drill = resourceOf(await postDrill(request, tenantA, report.id, { dataset: 'stages', value: 'n', row: { kind: won.kind, keys: won.keys } })).attributes;
    const list = drill.list as { collection: string; query: Record<string, string> };
    expect(list.collection).toBe(deals);
    const reply = await call(request, tenantA, 'GET', `/api/${list.collection}?${new URLSearchParams(list.query).toString()}`);
    expect(reply.status, show(reply)).toBe(200);
    expect(idsOf(reply)).toHaveLength(3);
    // A list has no condition on a field of another record.
    const north = listOf(regions.rows).find((row) => listOf(row.keys)[0]?.value === 'north') as Json;
    const across = await postDrill(request, tenantA, report.id, { dataset: 'regions', row: { kind: north.kind, keys: north.keys } });
    expect(across.status, show(across)).toBe(201);
    expect(resourceOf(across).attributes.list).toBeNull();
  });
});
