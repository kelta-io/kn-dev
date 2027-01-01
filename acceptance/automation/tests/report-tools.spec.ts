/**
 * P11.07 — the flow tools `report.run` and `report.send` (kn-dev spec specs/p11/07-everywhere.md §6:
 * R15–R18, R17a, R17b). How a message is made, and what its run says, is `report-delivery.spec.ts`; at
 * a node, for a flow with no person, and what a change of the report does, kn-core's own tests.
 *
 * Each record is read by who made it alone, so a report says something else to each reader.
 * MAILPIT_URL is required.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import { grantOwnedRecordAccess, releaseOwnedRecordAccess } from '../../support/owned-record-access';
import { admin, call, create, dropScratch, member, need, resourceOf, resourcesOf, scratchCollection, show, until, update, type ApiResult, type Client, type Resource, type Scratch } from '../support/api';
import { createFlow, deleteFlow, errorNameOf, finishedRun, launched, outputOf, postFlow } from '../support/flows';
import { MAIL_TIMEOUT_MS, newestMailsTo, type MailWithFiles } from '../support/mail';
import { forSlice } from '../support/slices';
import { wire } from '../../support/wire';

type Json = Record<string, unknown>;

const oneTask = (tool: string, parameters: Json): Json => ({
  startAt: 'Do', states: { Do: { type: 'task', tool, parameters, resultPath: '$.result', end: true } },
});

test.describe('P11.07 reports in flows', forSlice('p11/07'), () => {
  const prefix = `acc_p1107f_${Date.now().toString(36)}`;
  let jobs: Scratch | null = null;
  let grant: Awaited<ReturnType<typeof grantOwnedRecordAccess>> | undefined;
  const flows: string[] = [];
  const reports: string[] = [];
  const people = new Map<Client, { readonly id: string; readonly address: string }>();
  const as = (request: APIRequestContext, client: Client) => (method: 'GET' | 'POST' | 'PATCH' | 'DELETE', path: string, body?: Json) => call(request, client, method, path, body);
  const settle = async (what: string, check: () => Promise<boolean>): Promise<void> => {
    expect(await until(check, (ok) => ok, 60_000), what).toBe(true);
  };
  const other = (): Client => need(member, 'MEMBER_TOKEN is required');
  const who = (client: Client) => people.get(client) as { readonly id: string; readonly address: string };

  test.beforeAll(async ({ request }) => {
    test.setTimeout(240_000);
    jobs = await scratchCollection(request, admin, [{ name: 'region', type: 'STRING' }, { name: 'hours', type: 'INTEGER' }], { canRead: true, canCreate: true });
    grant = await grantOwnedRecordAccess(as(request, admin), settle, true, jobs, { canRead: true, canCreate: true }, as(request, other()));
    const owned = await update(request, admin, `/api/collections/${jobs.id}`, 'collections', jobs.id, { ownerField: 'createdBy', ownerScope: 'ALL', ownerScopeReads: true });
    expect(owned.status, show(owned)).toBe(200);
    // The administrator sees all five; the member two.
    for (const [client, regions] of [[admin, ['North', 'North', 'South']], [other(), ['South', 'South']]] as const) {
      const me = resourceOf(await call(request, client, 'GET', '/api/me'));
      people.set(client, { id: me.id, address: String(me.attributes.email) });
      for (const region of regions) {
        const row = await until(() => create(request, client, `/api/${jobs?.name}`, String(jobs?.name), { region, hours: 2 }), ({ status }) => status === 201, 60_000);
        expect(row.status, show(row)).toBe(201);
      }
    }
  });

  test.afterAll(async ({ request }) => {
    for (const id of flows.reverse()) await deleteFlow(request, admin, id);
    for (const id of reports) await call(request, admin, 'DELETE', `/api/reports/${id}`);
    if (grant !== undefined) await releaseOwnedRecordAccess(as(request, admin), settle, grant);
    await dropScratch(request, admin, jobs);
  });

  /** A report of the workspace: its name. */
  async function ours(request: APIRequestContext, title: string, datasets?: Json[]): Promise<string> {
    const definition = { schemaVersion: 1, datasets: datasets ?? [
      { key: 'regions', title: 'Regions', collection: jobs?.name, rows: [{ key: 'region', field: 'region' }], values: [{ key: 'n', fn: 'count', label: 'Jobs' }, { key: 'hours', fn: 'sum', field: 'hours' }] },
      { key: 'list', title: 'List', collection: jobs?.name, kind: 'records', fields: [{ key: 'region', field: 'region' }] },
    ] };
    const reply = await create(request, admin, '/api/reports', 'reports', { displayName: `${prefix} ${title}`, definition });
    expect(reply.status, show(reply)).toBe(201);
    const { id, attributes } = resourceOf(reply);
    reports.push(id);
    const published = await create(request, admin, '/api/report-transfers', 'report-transfers', { to: 'workspace' }, { report: { data: { type: 'reports', id } } });
    expect(published.status, show(published)).toBe(201);
    return String(attributes.name);
  }

  async function ran(request: APIRequestContext, definition: Json, extra: Json = {}): Promise<Resource> {
    const flow = await createFlow(request, admin, { definition, ...extra });
    flows.push(flow.id);
    return finishedRun(request, admin, await launched(request, admin, flow.id, {}));
  }

  const answered = async (request: APIRequestContext, tool: string, parameters: Json, extra: Json = {}): Promise<Json> => {
    const run = await ran(request, oneTask(tool, parameters), extra);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    return outputOf(run).result as Json;
  };
  const failed = async (request: APIRequestContext, tool: string, parameters: Json, extra: Json = {}): Promise<string | undefined> => {
    const run = await ran(request, oneTask(tool, parameters), extra);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('FAILED');
    return errorNameOf(run);
  };

  const holding = async (request: APIRequestContext, address: string, title: string): Promise<MailWithFiles[]> =>
    (await newestMailsTo(request, address)).filter(({ html }) => html.includes(`${prefix} ${title}`));
  const arrived = async (request: APIRequestContext, address: string, title: string): Promise<MailWithFiles> => {
    const mails = await until(() => holding(request, address, title), ({ length }) => length > 0, MAIL_TIMEOUT_MS);
    expect(mails, `one mail of ${title} to ${address}`).toHaveLength(1);
    return mails[0];
  };
  /** The run a flow began, once it is over, as the one it ran as reads it. */
  const over = async (request: APIRequestContext, id: unknown): Promise<Resource> =>
    until(async () => resourceOf(await call(request, admin, 'GET', `/api/report-schedule-runs/${String(id)}`)), ({ attributes }) => attributes.status !== 'running', 60_000);

  test('totals, groups and a branch on a figure', async ({ request }) => {
    const report = await ours(request, 'Figures');
    const definition = {
      startAt: 'Ask', states: {
        Ask: { type: 'task', tool: 'report.run', parameters: { report }, resultPath: '$.figures', next: 'Many' },
        Many: { type: 'choice', choices: [{ variable: '$.figures.datasets.regions.total.n', operator: 'gt', value: 4, next: 'Yes' }], default: 'No' },
        Yes: { type: 'pass', result: 'many', resultPath: '$.said', end: true },
        No: { type: 'pass', result: 'few', resultPath: '$.said', end: true },
      },
    };
    const run = await ran(request, definition);
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const { figures, said } = outputOf(run) as { figures: { ranAt: string; datasets: Record<string, Json> }; said: string };
    expect(said).toBe('many');
    expect(Date.parse(figures.ranAt)).toBeGreaterThan(0);
    expect(figures.datasets.regions).toMatchObject({ status: 'ok', total: { n: 5, hours: 10 } });
    const groups = figures.datasets.regions.groups as { keys: Json; values: Json }[];
    expect(groups.map(({ keys, values }) => [keys.region, values.n]).sort()).toEqual([['North', 2], ['South', 3]]);
    expect(figures.datasets.list, 'records never go to a flow').toEqual({ status: 'notReturned' });
    // It is no run of the person's own.
    const mine = await call(request, admin, 'GET', '/api/report-runs?page[size]=100&sort=-createdAt');
    expect(mine.status, show(mine)).toBe(200);
    expect(reports.some((id) => JSON.stringify(mine.body).includes(id)), 'nothing in their history').toBe(false);
  });

  test('each error has a name a flow can catch', async ({ request }) => {
    const report = await ours(request, 'Errors');
    const literal = await postFlow(request, admin, { definition: oneTask('report.run', { report: 'no-such-report' }) });
    expect(literal.status, 'a name that is written down is checked at once').toBe(400);
    const named = (name: string): Json => ({ startAt: 'Name', states: {
      Name: { type: 'pass', result: name, resultPath: '$.name', next: 'Do' },
      Do: { type: 'task', tool: 'report.run', parameters: { 'report.$': '$.name' }, resultPath: '$.result', end: true, catch: [{ errorEquals: ['Report.NotFound'], resultPath: '$.error', next: 'Caught' }] },
      Caught: { type: 'pass', result: 'caught', resultPath: '$.said', end: true },
    } });
    const caught = await ran(request, named('no-such-report'));
    expect([caught.attributes.status, outputOf(caught).said], JSON.stringify(caught.attributes)).toEqual(['SUCCEEDED', 'caught']);
    expect(await failed(request, 'report.run', { report, parameters: { nothing: 1 } })).toBe('Report.ParametersInvalid');
    expect(await failed(request, 'report.run', { report, datasets: ['nothing'] })).toBe('Report.ParametersInvalid');
    // A collection closed to flows closes its reports, at the save and at the run of a flow that is there.
    const open = await createFlow(request, admin, { definition: oneTask('report.run', { report }) });
    flows.push(open.id);
    const close = async (flowAccess: string): Promise<ApiResult> => update(request, admin, `/api/collections/${jobs?.id}`, 'collections', String(jobs?.id), { flowAccess });
    expect((await close('none')).status).toBe(200);
    try {
      await settle('flows may not read the collection', async () => {
        const run = await finishedRun(request, admin, await launched(request, admin, open.id, {}));
        return errorNameOf(run) === 'Report.Forbidden';
      });
      expect((await postFlow(request, admin, { definition: oneTask('report.send', { report, recipients: [who(admin).id] }) })).status).toBe(422);
    } finally {
      expect((await close('write')).status).toBe(200);
    }
  });

  test('own figures, and a report that a flow names stays', async ({ request }) => {
    test.setTimeout(180_000);
    const report = await ours(request, 'Sent', [{ key: 'all', title: 'All', collection: jobs?.name, values: [{ key: 'n', fn: 'count', label: 'Jobs' }] }]);
    const said = await answered(request, 'report.send', { report, recipients: [who(admin).id, who(other()).id], channels: ['email'] }, { runAs: who(admin).address });
    expect(Object.keys(said), 'the run, and nothing of what became of it').toEqual(['run']);
    for (const [client, count] of [[admin, '5'], [other(), '2']] as const) {
      const mail = await arrived(request, who(client).address, 'Sent');
      expect(mail.text.replace(/\s+/g, ' ')).toContain(`Jobs: ${count}`);
    }
    const run = await over(request, said.run);
    expect(run.attributes).toMatchObject({ status: 'done', recipients: 2, slot: null, test: false });
    expect(String(run.attributes.flow)).toMatch(/^acc-flow/);
    expect((await call(request, other(), 'GET', `/api/report-schedule-runs/${String(said.run)}`)).status).toBe(404);
    const id = reports[reports.length - 1];
    const gone = await call(request, admin, 'DELETE', `/api/reports/${id}`);
    expect(gone.status, show(gone)).toBe(409);
  });

  test('a copy needs the permission, and somebody who cannot open it is not told of', async ({ request }) => {
    const report = await ours(request, 'Copied');
    const copy = { report, recipients: [who(other()).id], data: 'copy' };
    // Nobody holds it at first, the administrator included.
    expect(await failed(request, 'report.send', copy, { runAs: who(admin).address })).toBe('Report.Forbidden');
    expect(await failed(request, 'report.send', copy)).toBe('Report.Forbidden');
    const nobody = wire('usr', '00000000-0000-4000-8000-000000000001');
    expect(await failed(request, 'report.send', { report, recipients: [nobody] })).toBe('Report.ParametersInvalid');
  });

  test('a stop outlives the flow', async ({ request }) => {
    test.setTimeout(240_000);
    const report = await ours(request, 'Stopped');
    const name = `${prefix.replace(/_/g, '-')}-stopped`;
    const send = async (): Promise<Resource> => {
      const made = await createFlow(request, admin, { name, runAs: who(admin).address, definition: oneTask('report.send', { report, recipients: [who(other()).id], channels: ['in-app', 'email'] }) });
      const run = await finishedRun(request, admin, await launched(request, admin, made.id, {}));
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      const ended = await over(request, (outputOf(run).result as Json).run);
      await deleteFlow(request, admin, made.id);
      return ended;
    };
    await send();
    await arrived(request, who(other()).address, 'Stopped');
    const rows = async (): Promise<Resource[]> => resourcesOf(await call(request, other(), 'GET', '/api/report-subscriptions?page[size]=100')).filter(({ attributes }) => attributes.flow === name);
    const [row] = await rows();
    expect(row.attributes).toMatchObject({ reportTitle: `${prefix} Stopped`, cron: null, timeZone: null, stopped: false, mine: false });
    const stop = (stopped: boolean) => update(request, other(), `/api/report-subscriptions/${row.id}`, 'report-subscriptions', row.id, { stopped });
    expect((await stop(true)).status).toBe(200);
    await send();
    expect(await holding(request, who(other()).address, 'Stopped')).toHaveLength(1);
    expect((await rows())[0].attributes.stopped, 'they can have it again').toBe(true);
    expect((await stop(false)).status).toBe(200);
  });
});
