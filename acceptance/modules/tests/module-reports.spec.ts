/**
 * P11.07 — reports that a module brings (kn-dev spec specs/p11/07-everywhere.md §6: K4, R19). Each
 * case serves versions from the suite's module fixture, as `install-consent.spec.ts` does, and
 * removes what it made.
 */
import type { APIRequestContext } from '@playwright/test';

import { admin, call, create, member, need, resourceOf, resourcesOf, show, uniqueName, until, type Client, type Resource } from '../support/api';
import { applyOf, blockersOf, digestOf, dropVersionQuietly, installVersion, planAndApply, planOf, storeVersion, uninstallQuietly, warningsOf } from '../support/installs';
import type { ModuleFixture } from '../support/module-fixture.mjs';
import { moduleId, publishModule, type Json, type TreeFile } from '../support/modules';
import { dropScratch, scratchCollection, type Scratch } from '../support/principals';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';
import { packagePrefix, packagePrefixes } from '../../support/package-prefix';

const records = (type: string, rows: readonly Json[]): TreeFile => ({
  path: `records/${type}.json`, content: `${JSON.stringify({ collection: type, records: rows }, null, 2)}\n`,
});
const countOf = (collection: string, title = 'Rows'): Json => ({
  schemaVersion: 1, datasets: [{ key: 'd', title, collection, values: [{ key: 'n', fn: 'count' }] }],
});

test.describe('P11.07 reports in a module', forSlice('p11/07'), () => {
  const installs: string[] = [];
  const versions: string[] = [];
  const rows: string[] = [];
  const visits = uniqueName('acc_p1107v');
  let scratch: Scratch | null = null;

  test.beforeAll(async ({ request }) => { scratch = await scratchCollection(request, admin, { canRead: true }, visits); });
  test.afterAll(async ({ request }) => { await dropScratch(request, admin, scratch); });

  test.afterEach(async ({ request }) => {
    for (const path of rows.splice(0).reverse()) await call(request, admin, 'DELETE', path);
    for (const id of installs.splice(0).reverse()) await uninstallQuietly(request, admin, id);
    for (const id of versions.splice(0).reverse()) await dropVersionQuietly(request, admin, id);
  });

  async function served(request: APIRequestContext, fixture: ModuleFixture, id: string, version: string, files: readonly TreeFile[]): Promise<string> {
    const stored = await storeVersion(request, admin, publishModule(fixture, { id, version, packageFiles: files }));
    versions.push(stored);
    return stored;
  }

  const report = (name: string, definition: Json, more: Json = {}): Json => ({ name, displayName: `Report ${name}`, definition, ...more });
  const named = async (request: APIRequestContext, name: string, client: Client = admin): Promise<Resource | undefined> => {
    const reply = await call(request, client, 'GET', `/api/reports?filter[name][eq]=${encodeURIComponent(name)}`);
    expect(reply.status, show(reply)).toBe(200);
    return resourcesOf(reply)[0];
  };

  test('installs with no owner, a changed one survives an upgrade, a removal warns of schedules', async ({ request, moduleFixture: fixture }) => {
    test.setTimeout(240_000);
    const id = moduleId();
    const [folder, name, second] = [`${id}.figures`, `${id}.people`, `${id}.flows`];
    const files = (title: string, more: readonly Json[] = []): TreeFile[] => [
      records('report-folders', [{ name: folder, displayName: 'Figures' }]),
      records('reports', [report(name, countOf(visits, title), { folder }), ...more]),
    ];
    const first = await served(request, fixture, id, '1.0.0', files('People', [report(second, countOf(visits))]));
    const install = await installVersion(request, admin, first);
    installs.push(install);
    const made = await until(() => named(request, name), (row) => row !== undefined, 30_000) as Resource;
    expect(made.attributes.visibility, 'a report of the workspace, and not of who installed it').toBe('workspace');
    expect(made.relationships?.owner?.data ?? null).toBeNull();
    const seen = await named(request, name, need(member, 'MEMBER_TOKEN is required'));
    expect(seen?.id, 'every member opens it').toBe(made.id);

    // An administrator changed the title; the next version leaves it alone.
    const change = { data: { type: 'reports', id: made.id, attributes: { displayName: 'Our people' } } };
    const changed = await call(request, admin, 'PATCH', `/api/reports/${made.id}`, change);
    expect(changed.status, show(changed)).toBe(200);
    const schedule = await create(request, admin, '/api/report-schedules', 'report-schedules', {
      cron: '0 3 29 2 *', timeZone: 'UTC', channels: ['in-app'], recipients: [{ kind: 'user', id: resourceOf(await call(request, admin, 'GET', '/api/me')).id }],
    }, { report: { data: { type: 'reports', id: (await named(request, second))?.id } } });
    expect(schedule.status, show(schedule)).toBe(201);
    const upgrade = { operation: 'upgrade', installId: install, versionId: await served(request, fixture, id, '1.1.0', files('All people')) } as const;
    const plan = await planOf(request, admin, upgrade);
    expect(blockersOf(plan), show(plan)).toEqual([]);
    const warning = warningsOf(plan).find(({ code }) => code === 'REPORT_SCHEDULES_REMOVED');
    expect(warning?.meta?.schedules, show(plan)).toBe(1);
    const applied = await applyOf(request, admin, upgrade, digestOf(plan), true);
    expect(applied.status, show(applied)).toBe(201);
    await until(() => named(request, second), (row) => row === undefined, 30_000);
    expect(await named(request, second)).toBeUndefined();
    expect((await named(request, name))?.attributes.displayName).toBe('Our people');
  });

  test('needs PUBLISH_REPORTS', async ({ request, moduleFixture: fixture }) => {
    const id = moduleId();
    const version = await served(request, fixture, id, '1.0.0', [records('reports', [report(`${id}.people`, countOf(visits))])]);
    // Installing at all is the administrator's; the built-in profile has both, so only the plan's words say it.
    const refused = await planOf(request, need(member, 'MEMBER_TOKEN is required'), { operation: 'install', versionId: version });
    expect(refused.status, show(refused)).toBe(403);
    const plan = await planOf(request, admin, { operation: 'install', versionId: version });
    expect(blockersOf(plan), show(plan)).toEqual([]);
  });

  test('a misfit blocks, a foreign name is refused', async ({ request, moduleFixture: fixture }) => {
    const id = moduleId();
    const planned = async (label: string, row: Json) => {
      const version = await served(request, fixture, id, `1.0.${versions.length}`, [records('reports', [row])]);
      const plan = await planOf(request, admin, { operation: 'install', versionId: version });
      expect(plan.status, `${label}: ${show(plan)}`).toBe(200);
      return blockersOf(plan);
    };
    const missing = await planned('a collection that is not there', report(`${id}.a`, countOf('no_such_collection')));
    const finding = missing.find(({ code }) => code === 'MODULE_REPORT_INVALID');
    expect(finding?.meta, JSON.stringify(missing)).toMatchObject({ type: 'reports', key: `${id}.a`, file: 'records/reports.json' });
    expect(JSON.stringify(finding?.meta?.problems)).toContain('no_such_collection');
    const unfit = { ...countOf(visits), datasets: [{ key: 'd', title: 'x', collection: visits, values: [{ key: 'n', fn: 'sum', field: 'label' }] }] };
    expect((await planned('a sum of texts', report(`${id}.b`, unfit))).map(({ code }) => code)).toContain('MODULE_REPORT_INVALID');
    expect((await planned('a name of no module', report('people', countOf(visits)))).map(({ code }) => code)).toContain('MODULE_NAME_NOT_ALLOWED');
    // Nor may a person take a module's name.
    const taken = await create(request, admin, '/api/reports', 'reports', { ...report(`${id}.people`, countOf(visits)) });
    expect([400, 409, 422], show(taken)).toContain(taken.status);
  });

  test('a report on what the same package brings', async ({ request, moduleFixture: fixture }) => {
    test.setTimeout(240_000);
    const id = moduleId();
    const collection = uniqueName('acc_p1107m');
    const prefix = packagePrefix(await packagePrefixes(request, admin, call, [collection]), collection);
    const files = (field: string): TreeFile[] => [
      records('collections', [{ name: collection, displayName: 'Visits', idPrefix: prefix }]),
      records('fields', [{ collectionId: collection, name: 'hours', fieldType: 'INTEGER', displayName: 'Hours' }]),
      records('reports', [report(`${id}.hours`, { schemaVersion: 1, datasets: [{ key: 'd', title: 'Hours', collection, values: [{ key: 'n', fn: 'sum', field }] }] })]),
    ];
    const wrong = await planOf(request, admin, { operation: 'install', versionId: await served(request, fixture, id, '1.0.0', files('minutes')) });
    expect(blockersOf(wrong).map(({ code }) => code), show(wrong)).toContain('MODULE_REPORT_INVALID');
    const { applied } = await planAndApply(request, admin, { operation: 'install', versionId: await served(request, fixture, id, '1.0.1', files('hours')) });
    installs.push(String(resourceOf(applied).relationships?.tenantModule?.data && (resourceOf(applied).relationships?.tenantModule?.data as { id: string }).id));
    const made = await until(() => named(request, `${id}.hours`), (row) => row !== undefined, 30_000);
    const run = await until(() => create(request, admin, '/api/report-runs', 'report-runs', {}, { report: { data: { type: 'reports', id: made?.id } } }), ({ status }) => status === 201, 60_000);
    expect(run.status, show(run)).toBe(201);
  });
});
