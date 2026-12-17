/**
 * P8.19 — member flow launches: a flow its admin opens to named profiles, run from a record page
 * (spec: kn-dev/specs/p8/19-member-flow-launch.md, §6).
 *
 * Kelta Next only. Black-box through `/api/flows`, `/api/flow-runs`, `/api/launchable-flows`, the
 * record routes of a scratch "quotes" collection, `/api/admin/setting-values` and kn-mcp's endpoint
 * (support/mcp.ts). Status (2026-12-05): written with the spec, not yet run; every case skips until
 * slice p8/19 is built. Environment: support/api.ts (`API_BASE_URL`, `API_TOKEN`); no member token
 * is needed: the suite makes its own users.
 *
 * The setup makes two profiles, "Sales Rep <run>" and "Support Agent <run>" (`API_ACCESS`), a
 * quotes collection both read and only the Sales Rep profile creates and edits, owner-scoped for
 * writes (`ownerScope: ALL`, `ownerScopeReads: false`, spec p2/25 R4) so a rep edits only the
 * quotes they made; one INTERNAL user on each profile, called through an admin-minted PAT; a quote
 * of the rep's and one of the admin's; and the manual flow "send-quote-<run>" on quotes with
 * `launchers.profiles: [Sales Rep]` and an `inputSchema`. The cases run in order in one worker:
 * a launcher's active-run cap (R12) counts every run of theirs that has not ended, so each case
 * waits for the runs it starts. Flows a case makes are deleted after it; the rest after the suite.
 * Runs stay until retention.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  anonymous,
  call,
  create,
  dropScratch,
  errorsOf,
  expectError,
  isRecord,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  uniqueName,
  until,
  update,
  type ApiResult,
  type Client,
  type Resource,
  type Scratch,
} from '../support/api';
import { createFlow, deleteFlow, errorNameOf, finishedRun, launch, outputOf, relatedId } from '../support/flows';
import { callTool, catalog, documentOf, enumOf, mcpInstalled, type Tool } from '../support/mcp';
import { effectiveSetting, removeTenantSetting, writeTenantSetting } from '../support/retention';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';
import { HOUR, cancel, timeWait } from '../support/waits';
import { wire } from '../../support/wire';

type Json = Record<string, unknown>;

/** The run attributes a launcher and a record's reader may see (spec p3/12 C6, p8/19 R18). */
const PROJECTED = ['status', 'flowName', 'flowDisplayName', 'trigger', 'queuedAt', 'startedAt', 'finishedAt'];
/** The attributes of a `launchable-flows` resource (R14). */
const LAUNCHABLE = ['name', 'displayName', 'description', 'collection', 'inputSchema'];
const FLOW_TOOLS = ['describe_flow', 'get_flow_run', 'list_flow_runs', 'run_flow'];
const LIMIT_KEY = 'flows.launch.max-active-per-user';
const UNKNOWN_ID = wire('rec', '01900000-0000-7000-8000-000000000000');

const INPUT_SCHEMA = {
  type: 'object',
  properties: { message: { type: 'string', maxLength: 200 } },
  additionalProperties: false,
};

/** A flow that returns the launched record's title, as the caller read it, at `$.seen.title`. */
const READS_RECORD = {
  startAt: 'Seen',
  states: { Seen: { type: 'pass', parameters: { 'title.$': '$.record.attributes.title' }, resultPath: '$.seen', end: true } },
};

function json(value: unknown): Json {
  return isRecord(value) ? value : {};
}

/** A `manual` trigger on `collection` whose launchers are `launchers`. */
function launchable(collection: string, launchers: Json): Json {
  return { type: 'manual', config: { collection, launchers } };
}

/** Retries a setup write while it answers `503` (a tenant converging after a grant edit). */
async function whileBusy(write: () => Promise<ApiResult>): Promise<ApiResult> {
  const deadline = Date.now() + 15_000;
  let result = await write();
  while (result.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    result = await write();
  }
  return result;
}

async function createProfile(request: APIRequestContext, name: string): Promise<string> {
  const created = await whileBusy(() => create(request, admin, '/api/profiles', 'profiles', { name, description: 'kn-acceptance p8/19' }));
  expect(created.status, show(created)).toBe(201);
  return resourceOf(created).id;
}

async function grantSystem(request: APIRequestContext, profile: string, permissionName: string): Promise<void> {
  const granted = await whileBusy(() =>
    create(request, admin, '/api/profile-system-permissions', 'profile-system-permissions', { permissionName }, {
      profileId: { data: { type: 'profiles', id: profile } },
    }),
  );
  expect(granted.status, show(granted)).toBe(201);
}

async function grantObject(request: APIRequestContext, profile: string, collection: Scratch, crud: Json): Promise<void> {
  const granted = await whileBusy(() =>
    create(
      request,
      admin,
      '/api/profile-object-permissions',
      'profile-object-permissions',
      { canCreate: false, canRead: false, canEdit: false, canDelete: false, ...crud },
      {
        profileId: { data: { type: 'profiles', id: profile } },
        collectionId: { data: { type: 'collections', id: collection.id } },
      },
    ),
  );
  expect(granted.status, show(granted)).toBe(201);
}

/** Owner-scopes `collection` on `createdBy` (spec p2/25). */
async function ownerScoped(request: APIRequestContext, collection: Scratch, ownerScopeReads: boolean): Promise<void> {
  const scoped = await update(request, admin, `/api/collections/${collection.id}`, 'collections', collection.id, {
    ownerField: 'createdBy',
    ownerScope: 'ALL',
    ownerScopeReads,
  });
  expect(scoped.status, show(scoped)).toBe(200);
}

/** An ACTIVE internal user on `profile`, called through a PAT the admin mints. */
async function userOn(request: APIRequestContext, profile: string, label: string): Promise<{ client: Client; userId: string }> {
  const email = `${uniqueName('acc-p819').replace(/_/g, '-')}@example.com`;
  const created = await create(request, admin, '/api/users', 'users', { email, userType: 'INTERNAL', status: 'ACTIVE' }, {
    profileId: { data: { type: 'profiles', id: profile } },
  });
  expect(created.status, show(created)).toBe(201);
  const userId = resourceOf(created).id;
  const minted = await call(request, admin, 'POST', `/api/admin/users/${userId}/tokens`, {
    data: {
      type: 'personal-access-tokens',
      attributes: { name: uniqueName('acc-p819'), expiresAt: new Date(Date.now() + 86_400_000).toISOString() },
    },
  });
  // The answer holds the token: the message names the step, never the body.
  expect(minted.status, `mint a PAT for ${label}`).toBe(201);
  const token = registerSecret(String(resourceOf(minted).attributes.token));
  return { client: { label, base: admin.base, token }, userId };
}

/** Waits until `client` reads `collection`'s records (a new grant has converged). */
async function readsCollection(request: APIRequestContext, client: Client, collection: Scratch): Promise<void> {
  const read = await until(
    () => call(request, client, 'GET', `/api/${collection.name}?page[size]=1`),
    (result) => result.status === 200,
    30_000,
  );
  expect(read.status, `${client.label} reads ${collection.name}: ${show(read)}`).toBe(200);
}

/** Creates a record of `collection` as `client`, retrying while a new grant converges. */
async function postRecord(request: APIRequestContext, client: Client, collection: Scratch, attributes: Json): Promise<Resource> {
  const made = await until(
    () => create(request, client, `/api/${collection.name}`, collection.name, attributes),
    (result) => result.status === 201,
    30_000,
  );
  expect(made.status, show(made)).toBe(201);
  return resourceOf(made);
}

/** POST /api/flow-runs for `flowId` on `record` with `input` (and any extra attributes); asserts nothing. */
function launchOn(
  request: APIRequestContext,
  client: Client,
  flowId: string,
  record: { type: string; id: string },
  attributes: Json = { input: {} },
): Promise<ApiResult> {
  return create(request, client, '/api/flow-runs', 'flow-runs', attributes, {
    flow: { data: { type: 'flows', id: flowId } },
    record: { data: record },
  });
}

/** Asserts R18's projection of a run resource (`data` of an answer) launched by `actorId` on `recordId`. */
function expectProjected(data: unknown, actorId: string, recordId: string): void {
  const resource = json(data);
  const shown = JSON.stringify(resource);
  expect(resource.type, shown).toBe('flow-runs');
  const attributes = json(resource.attributes);
  expect(Object.keys(attributes).filter((name) => !PROJECTED.includes(name)), `only projected attributes in ${shown}`).toEqual([]);
  expect(attributes.input, 'no input').toBeUndefined();
  expect(attributes.output, 'no output').toBeUndefined();
  expect(attributes.trigger, shown).toEqual({ type: 'launch' });
  const relationships = json(resource.relationships);
  expect(Object.keys(relationships).sort(), shown).toEqual(['actor', 'record']);
  for (const value of Object.values(relationships)) expect(Object.keys(json(value)), shown).toEqual(['data']);
  expect(json(json(relationships.actor).data).id, shown).toBe(actorId);
  expect(json(json(relationships.record).data).id, shown).toBe(recordId);
  expect(resource.meta, 'no resource meta').toBeUndefined();
  expect(String(json(resource.links).self ?? ''), shown).toMatch(new RegExp(`/api/flow-runs/${String(resource.id)}$`));
}

/** The error objects of a refusal without per-request members, for comparing two refusals. */
function refusal(result: ApiResult): Json[] {
  return errorsOf(result).map((error) => {
    const raw = error as unknown as Json;
    return { status: raw.status, code: raw.code, title: raw.title, detail: raw.detail, source: raw.source, meta: raw.meta };
  });
}

/** Asserts R7's refusal: `403 FORBIDDEN` and no `meta` on any error object. */
function expectNotLaunchable(result: ApiResult): void {
  const error = expectError(result, 403, 'FORBIDDEN');
  expect(error.meta, `no meta in ${show(result)}`).toBeUndefined();
}

/** The admin's email: what a flow's `runAs` names. */
async function adminEmail(request: APIRequestContext): Promise<string> {
  const read = await call(request, admin, 'GET', '/api/me');
  expect(read.status, show(read)).toBe(200);
  return String(resourceOf(read).attributes.email);
}

function cacheControl(result: ApiResult): string {
  return (result.headers['cache-control'] ?? '').replace(/\s+/g, ' ').trim();
}

test.describe('P8.19 member flow launches', forSlice('p8/19'), () => {
  test.describe.configure({ mode: 'serial' });

  const run = uniqueName('r').slice(2).replace(/_/g, '');
  const salesRep = `Sales Rep ${run}`;
  const supportAgent = `Support Agent ${run}`;
  const profiles: string[] = [];
  const users: string[] = [];
  const scratches: Scratch[] = [];
  const flows: string[] = [];
  let repProfile = '';
  let supportProfile = '';
  let quotes: Scratch;
  let rep: Client;
  let repId = '';
  let support: Client;
  let repQuote: Resource;
  let adminQuote: Resource;
  let sendQuote: Resource;

  async function scratch(request: APIRequestContext): Promise<Scratch> {
    const made = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }]);
    scratches.push(made);
    return made;
  }

  /** A flow made by one case: deleted after it. */
  async function flow(request: APIRequestContext, attributes: Json): Promise<Resource> {
    const made = await createFlow(request, admin, attributes);
    flows.push(made.id);
    return made;
  }

  /** A flow on quotes that the Sales Rep profile launches (`launchers` overrides). */
  function repFlow(request: APIRequestContext, launchers: Json = {}, attributes: Json = {}): Promise<Resource> {
    return flow(request, {
      displayName: 'Acceptance launch',
      trigger: launchable(quotes.name, { profiles: [salesRep], ...launchers }),
      ...attributes,
    });
  }

  function onQuote(record: Resource): { type: string; id: string } {
    return { type: quotes.name, id: record.id };
  }

  /** The rep launches `flowId` on their own quote and the run ends; returns the final run as the admin reads it. */
  async function repRun(request: APIRequestContext, flowId: string, input: Json = { message: 'hello' }): Promise<Resource> {
    const launched = await launchOn(request, rep, flowId, onQuote(repQuote), { input });
    expect(launched.status, show(launched)).toBe(201);
    return finishedRun(request, admin, resourceOf(launched).id);
  }

  test.beforeAll(async ({ request }) => {
    repProfile = await createProfile(request, salesRep);
    profiles.push(repProfile);
    supportProfile = await createProfile(request, supportAgent);
    profiles.push(supportProfile);
    for (const profile of profiles) await grantSystem(request, profile, 'API_ACCESS');

    quotes = await scratch(request);
    await ownerScoped(request, quotes, false);
    await grantObject(request, repProfile, quotes, { canRead: true, canCreate: true, canEdit: true });
    await grantObject(request, supportProfile, quotes, { canRead: true });

    const repUser = await userOn(request, repProfile, 'sales rep');
    rep = repUser.client;
    repId = repUser.userId;
    users.push(repId);
    const supportUser = await userOn(request, supportProfile, 'support agent');
    support = supportUser.client;
    users.push(supportUser.userId);
    await readsCollection(request, rep, quotes);
    await readsCollection(request, support, quotes);

    repQuote = await postRecord(request, rep, quotes, { title: 'rep quote' });
    adminQuote = await postRecord(request, admin, quotes, { title: 'admin quote' });

    sendQuote = await createFlow(request, admin, {
      name: `send-quote-${run}`,
      displayName: 'Send quote',
      description: 'Sends the quote to its customer',
      trigger: launchable(quotes.name, { profiles: [salesRep] }),
      inputSchema: INPUT_SCHEMA,
      definition: READS_RECORD,
    });
  });

  test.afterEach(async ({ request }) => {
    for (const id of flows.splice(0)) await deleteFlow(request, admin, id);
  });

  test.afterAll(async ({ request }) => {
    if (sendQuote !== undefined) await deleteFlow(request, admin, sendQuote.id);
    for (const id of users) await update(request, admin, `/api/users/${id}`, 'users', id, { status: 'INACTIVE' });
    for (const made of scratches.splice(0)) await dropScratch(request, admin, made);
    for (const id of profiles) await call(request, admin, 'DELETE', `/api/profiles/${id}`);
  });

  // ---------------------------------------------------------------------------------------------
  // Who may launch (R1–R3)
  // ---------------------------------------------------------------------------------------------

  test('launchers names profiles by name, sorted, and an unknown one is 400 reference', async ({ request }) => {
    const made = await flow(request, { trigger: launchable(quotes.name, { profiles: [supportAgent, salesRep] }) });
    const stored = async (): Promise<unknown> => {
      const read = await call(request, admin, 'GET', `/api/flows/${made.id}`);
      expect(read.status, show(read)).toBe(200);
      return json(json(json(resourceOf(read).attributes.trigger).config).launchers).profiles;
    };
    expect(await stored()).toEqual([salesRep, supportAgent]);
    const reordered = await update(request, admin, `/api/flows/${made.id}`, 'flows', made.id, {
      trigger: launchable(quotes.name, { profiles: [supportAgent, salesRep], recordAccess: 'edit' }),
    });
    expect(reordered.status, show(reordered)).toBe(200);
    expect(await stored()).toEqual([salesRep, supportAgent]);

    const unknown = await create(request, admin, '/api/flows', 'flows', {
      name: uniqueName('acc-flow').replace(/_/g, '-'),
      active: true,
      trigger: launchable(quotes.name, { profiles: [salesRep, `zz-no-such-profile-${run}`] }),
      definition: READS_RECORD,
    });
    if (unknown.status === 201) flows.push(resourceOf(unknown).id);
    expectError(unknown, 400, 'reference', '/data/attributes/trigger/config/launchers/profiles/1');
  });

  test("a profile a flow's launchers names cannot be deleted (409 IN_USE)", async ({ request }) => {
    const named = `Acc launcher ${run}`;
    const profile = await createProfile(request, named);
    profiles.push(profile);
    const made = await createFlow(request, admin, { trigger: launchable(quotes.name, { profiles: [named] }) });
    try {
      const refused = await call(request, admin, 'DELETE', `/api/profiles/${profile}`);
      expectError(refused, 409, 'IN_USE');
      expect(JSON.stringify(refused.body), 'meta.dependants names the flow').toContain(String(made.attributes.name));
    } finally {
      await deleteFlow(request, admin, made.id);
    }
    // The reference was the only thing holding it.
    const removed = await call(request, admin, 'DELETE', `/api/profiles/${profile}`);
    expect(removed.status, show(removed)).toBe(204);
    profiles.splice(profiles.indexOf(profile), 1);
  });

  test('launchers without a collection is 400 required', async ({ request }) => {
    const refused = await create(request, admin, '/api/flows', 'flows', {
      name: uniqueName('acc-flow').replace(/_/g, '-'),
      active: true,
      trigger: { type: 'manual', config: { launchers: { profiles: [salesRep] } } },
      definition: READS_RECORD,
    });
    if (refused.status === 201) flows.push(resourceOf(refused).id);
    expectError(refused, 400, 'required', '/data/attributes/trigger/config/collection');
  });

  // ---------------------------------------------------------------------------------------------
  // The launch (R5–R13)
  // ---------------------------------------------------------------------------------------------

  test('a sales rep launches send-quote on a quote and gets the projected run, acting as themself', async ({ request }) => {
    const launched = await launchOn(request, rep, sendQuote.id, onQuote(repQuote), { input: { message: 'hello' } });
    expect(launched.status, show(launched)).toBe(201);
    const id = resourceOf(launched).id;
    expectProjected(launched.body.data, repId, repQuote.id);
    expect(launched.body.meta, 'no top-level meta').toBeUndefined();
    expect(json(json(launched.body.data).attributes)).toMatchObject({ flowName: sendQuote.attributes.name, flowDisplayName: 'Send quote' });
    expect(launched.headers.location ?? '', 'Location is the run').toMatch(new RegExp(`/api/flow-runs/${id}$`));

    // The admin reads the run whole: it acted as the rep, and read the record as the rep.
    const done = await finishedRun(request, admin, id);
    expect(done.attributes, JSON.stringify(done.attributes)).toMatchObject({ status: 'SUCCEEDED', actorSource: 'CALLER' });
    expect(relatedId(done, 'actor')).toBe(repId);
    expect(relatedId(done, 'record')).toBe(repQuote.id);
    expect(done.attributes.input).toEqual({ message: 'hello' });
    expect(json(outputOf(done).seen).title).toBe('rep quote');
  });

  test("a support agent's launch is 403 FORBIDDEN with no meta", async ({ request }) => {
    expectNotLaunchable(await launchOn(request, support, sendQuote.id, onQuote(adminQuote)));
    // R5: a guest is 401 before anything else.
    const guest = await launchOn(request, anonymous, sendQuote.id, onQuote(adminQuote));
    expect(guest.status, show(guest)).toBe(401);
  });

  test('an inactive, unknown or record-triggered flow answers the same 403', async ({ request }) => {
    const notNamed = await launchOn(request, support, sendQuote.id, onQuote(repQuote));
    expectNotLaunchable(notNamed);
    const inactive = await repFlow(request, {}, { active: false });
    const recordTriggered = await flow(request, {
      trigger: { type: 'record', config: { collection: quotes.name, changeTypes: ['UPDATED'] } },
      runAs: await adminEmail(request),
    });
    const noLaunchers = await flow(request, { trigger: { type: 'manual', config: { collection: quotes.name } } });
    for (const [what, flowId] of [
      ['inactive', inactive.id],
      ['unknown', UNKNOWN_ID],
      ['record-triggered', recordTriggered.id],
      ['without launchers', noLaunchers.id],
    ]) {
      const refused = await launchOn(request, rep, flowId, onQuote(repQuote));
      expectNotLaunchable(refused);
      expect(refusal(refused), `${what} answers as a flow that does not name the caller`).toEqual(refusal(notNamed));
    }
  });

  test('removing the profile from launchers stops the next launch', async ({ request }) => {
    const made = await repFlow(request);
    expect((await repRun(request, made.id, {})).attributes.status).toBe('SUCCEEDED');
    const narrowed = await update(request, admin, `/api/flows/${made.id}`, 'flows', made.id, {
      trigger: launchable(quotes.name, { profiles: [supportAgent] }),
    });
    expect(narrowed.status, show(narrowed)).toBe(200);
    // The launch reads the flow's row in its own transaction: no wait for a cache.
    expectNotLaunchable(await launchOn(request, rep, made.id, onQuote(repQuote)));
  });

  test("a launcher's retry or test run is 403", async ({ request }) => {
    const own = await repRun(request, sendQuote.id);
    const retry = await create(request, rep, '/api/flow-runs', 'flow-runs', { mode: 'full' }, {
      retryOf: { data: { type: 'flow-runs', id: own.id } },
    });
    expectError(retry, 403, 'FORBIDDEN');
    expectError(await launchOn(request, rep, sendQuote.id, onQuote(repQuote), { input: {}, mode: 'full' }), 403, 'FORBIDDEN');
    expectError(await launchOn(request, rep, sendQuote.id, onQuote(repQuote), { input: {}, test: true }), 403, 'FORBIDDEN');
  });

  test('input outside the schema is 400 at its pointer, and a flow without a schema admits only {}', async ({ request }) => {
    expectError(
      await launchOn(request, rep, sendQuote.id, onQuote(repQuote), { input: { message: 5 } }),
      400,
      'type',
      '/data/attributes/input/message',
    );
    const schemaless = await repFlow(request);
    expectError(
      await launchOn(request, rep, schemaless.id, onQuote(repQuote), { input: { note: 'undeclared' } }),
      400,
      'inputNotAllowed',
      '/data/attributes/input',
    );
    expect((await repRun(request, schemaless.id, {})).attributes.status).toBe('SUCCEEDED');
  });

  test("a launcher must name a record; another collection's is 400 reference, an unreadable one 404", async ({ request }) => {
    expectError(await launch(request, rep, sendQuote.id, { message: 'no record' }), 400, 'required', '/data/relationships/record');

    const elsewhere = await scratch(request);
    const stranger = await postRecord(request, admin, elsewhere, { title: 'elsewhere' });
    expectError(
      await launchOn(request, rep, sendQuote.id, { type: elsewhere.name, id: stranger.id }),
      400,
      'reference',
      '/data/relationships/record',
    );

    const unknown = await launchOn(request, rep, sendQuote.id, { type: quotes.name, id: UNKNOWN_ID });
    expect(unknown.status, show(unknown)).toBe(404);

    // A collection whose reads are owner-scoped: the rep reads only their own rows, not the admin's.
    const scoped = await scratch(request);
    await ownerScoped(request, scoped, true);
    await grantObject(request, repProfile, scoped, { canRead: true, canCreate: true, canEdit: true });
    await readsCollection(request, rep, scoped);
    const hidden = await postRecord(request, admin, scoped, { title: 'not the rep’s' });
    expect((await call(request, rep, 'GET', `/api/${scoped.name}/${hidden.id}`)).status, 'precondition: the rep cannot read it').toBe(404);
    const onScoped = await flow(request, { trigger: launchable(scoped.name, { profiles: [salesRep], recordAccess: 'read' }) });
    const unreadable = await launchOn(request, rep, onScoped.id, { type: scoped.name, id: hidden.id });
    expect(unreadable.status, show(unreadable)).toBe(404);
    const missing = await launchOn(request, rep, onScoped.id, { type: scoped.name, id: UNKNOWN_ID });
    expect(missing.status, show(missing)).toBe(404);
    expect(errorsOf(unreadable).map((error) => error.code), 'one answer for unreadable and unknown').toEqual(
      errorsOf(missing).map((error) => error.code),
    );
  });

  test('recordAccess edit refuses a quote the rep can read but not edit; read admits it', async ({ request }) => {
    expect((await call(request, rep, 'GET', `/api/${quotes.name}/${adminQuote.id}`)).status, 'precondition: the rep reads it').toBe(200);
    const refused = expectError(await launchOn(request, rep, sendQuote.id, onQuote(adminQuote), { input: {} }), 403, 'FORBIDDEN');
    expect(json(refused.meta).reason, JSON.stringify(refused)).toBe('recordAccess');

    const reading = await repFlow(request, { recordAccess: 'read' });
    const launched = await launchOn(request, rep, reading.id, onQuote(adminQuote));
    expect(launched.status, show(launched)).toBe(201);
    expect((await finishedRun(request, admin, resourceOf(launched).id)).attributes.status).toBe('SUCCEEDED');
  });

  test('a launcher past flows.launch.max-active-per-user gets 429 FLOW_LAUNCH_LIMIT and no run', async ({ request }) => {
    const waiting = await repFlow(request, {}, { definition: timeWait({ seconds: HOUR }) });
    const started: string[] = [];
    const runsOf = async (): Promise<string[]> => {
      const listed = await call(request, admin, 'GET', `/api/flow-runs?filter[flow]=${waiting.id}&page[size]=200`);
      expect(listed.status, show(listed)).toBe(200);
      return resourcesOf(listed).map((item) => item.id);
    };
    try {
      const written = await writeTenantSetting(request, admin, LIMIT_KEY, 2);
      expect([200, 201], show(written)).toContain(written.status);
      await expect.poll(() => effectiveSetting(request, admin, LIMIT_KEY), { timeout: 15_000 }).toBe(2);

      for (let i = 0; i < 2; i += 1) {
        const launched = await launchOn(request, rep, waiting.id, onQuote(repQuote));
        expect(launched.status, show(launched)).toBe(201);
        started.push(resourceOf(launched).id);
      }
      const third = await launchOn(request, rep, waiting.id, onQuote(repQuote));
      if (third.status === 201) started.push(resourceOf(third).id);
      const refused = expectError(third, 429, 'FLOW_LAUNCH_LIMIT');
      expect(json(refused.meta).limit, JSON.stringify(refused)).toBe(2);
      expect((await runsOf()).sort(), 'no run for the refused launch').toEqual([...started].sort());

      // A MANAGE_WORKFLOWS launch is neither counted nor limited.
      const byAdmin = await launchOn(request, admin, waiting.id, onQuote(repQuote));
      expect(byAdmin.status, show(byAdmin)).toBe(201);
      started.push(resourceOf(byAdmin).id);
    } finally {
      for (const id of started) await cancel(request, admin, id);
      await removeTenantSetting(request, admin, LIMIT_KEY);
    }
  });

  test("a record write the launcher may not make fails the step, though the flow's runAs could", async ({ request }) => {
    // A collection the rep has no grant on; the admin (the flow's runAs) may write it.
    const ledger = await scratch(request);
    const entry = await postRecord(request, admin, ledger, { title: 'untouched' });
    const writes = await repFlow(request, {}, {
      runAs: await adminEmail(request),
      definition: {
        startAt: 'Write',
        states: {
          Write: {
            type: 'task',
            tool: 'record.update',
            parameters: { collection: ledger.name, id: entry.id, attributes: { title: 'changed by the flow' } },
            resultPath: '$.result',
            end: true,
          },
        },
      },
    });
    const done = await repRun(request, writes.id, {});
    expect(done.attributes, JSON.stringify(done.attributes)).toMatchObject({ status: 'FAILED', actorSource: 'CALLER' });
    expect(relatedId(done, 'actor')).toBe(repId);
    expect(errorNameOf(done) ?? '', JSON.stringify(done.attributes.error)).toMatch(/^Record\./);
    const after = await call(request, admin, 'GET', `/api/${ledger.name}/${entry.id}`);
    expect(after.status, show(after)).toBe(200);
    expect(resourceOf(after).attributes.title).toBe('untouched');
  });

  // ---------------------------------------------------------------------------------------------
  // The read the confirmation uses (R14, R15)
  // ---------------------------------------------------------------------------------------------

  test("launchable-flows lists exactly the caller's flows with the five attributes and nothing else", async ({ request }) => {
    const listed = await call(request, rep, 'GET', '/api/launchable-flows?page[size]=200');
    expect(listed.status, show(listed)).toBe(200);
    expect(cacheControl(listed)).toBe('private, no-store');
    const data = Array.isArray(listed.body.data) ? listed.body.data.map(json) : [];
    expect(data.map((item) => item.attributes === undefined ? null : json(item.attributes).name), show(listed)).toEqual([
      sendQuote.attributes.name,
    ]);
    for (const item of data) {
      expect(item.type).toBe('launchable-flows');
      expect(Object.keys(json(item.attributes)).filter((name) => !LAUNCHABLE.includes(name)), show(listed)).toEqual([]);
      expect(item.relationships, 'no relationships').toBeUndefined();
      expect(item.meta, 'no meta').toBeUndefined();
      expect(Object.keys(json(item.links)), show(listed)).toEqual(['self']);
    }
    expect(data[0]?.id).toBe(sendQuote.id);
    expect(json(data[0]?.attributes)).toEqual({
      name: sendQuote.attributes.name,
      displayName: 'Send quote',
      description: 'Sends the quote to its customer',
      collection: quotes.name,
      inputSchema: INPUT_SCHEMA,
    });

    const one = await call(request, rep, 'GET', `/api/launchable-flows/${sendQuote.id}`);
    expect(one.status, show(one)).toBe(200);
    expect(cacheControl(one)).toBe('private, no-store');
    expect(json(one.body.data)).toEqual(data[0]);
    const sparse = await call(
      request,
      rep,
      'GET',
      `/api/launchable-flows?filter[name][eq]=${encodeURIComponent(String(sendQuote.attributes.name))}&fields[launchable-flows]=displayName`,
    );
    expect(sparse.status, show(sparse)).toBe(200);
    expect(resourcesOf(sparse).map((item) => item.attributes)).toEqual([{ displayName: 'Send quote' }]);

    const theirs = await call(request, support, 'GET', '/api/launchable-flows?page[size]=200');
    expect(theirs.status, show(theirs)).toBe(200);
    expect(cacheControl(theirs)).toBe('private, no-store');
    expect(resourcesOf(theirs), 'the support agent may launch nothing').toEqual([]);

    // A MANAGE_WORKFLOWS holder may launch every active flow.
    const admins = await call(request, admin, 'GET', `/api/launchable-flows?filter[name][eq]=${encodeURIComponent(String(sendQuote.attributes.name))}`);
    expect(resourcesOf(admins).map((item) => item.id), show(admins)).toEqual([sendQuote.id]);

    expectError(await call(request, rep, 'GET', '/api/launchable-flows?filter[active][eq]=true'), 400, 'INVALID_QUERY');
    expectError(await call(request, rep, 'GET', '/api/launchable-flows?page[size]=201'), 400, 'INVALID_QUERY');
    expect((await call(request, anonymous, 'GET', '/api/launchable-flows')).status).toBe(401);
  });

  test('a flow the caller may not launch is 404 by id and absent by name', async ({ request }) => {
    const byName = (client: Client, name: unknown): Promise<ApiResult> =>
      call(request, client, 'GET', `/api/launchable-flows?filter[name][eq]=${encodeURIComponent(String(name))}`);
    const notTheirs = await call(request, support, 'GET', `/api/launchable-flows/${sendQuote.id}`);
    expectError(notTheirs, 404, 'NOT_FOUND');
    expect(cacheControl(notTheirs)).toBe('private, no-store');
    const unknown = await call(request, support, 'GET', `/api/launchable-flows/${UNKNOWN_ID}`);
    expectError(unknown, 404, 'NOT_FOUND');
    expect(errorsOf(notTheirs).map((error) => error.code)).toEqual(errorsOf(unknown).map((error) => error.code));
    const absent = await byName(support, sendQuote.attributes.name);
    expect(absent.status, show(absent)).toBe(200);
    expect(resourcesOf(absent)).toEqual([]);

    const inactive = await repFlow(request, {}, { active: false });
    expectError(await call(request, rep, 'GET', `/api/launchable-flows/${inactive.id}`), 404, 'NOT_FOUND');
    expect(resourcesOf(await byName(rep, inactive.attributes.name))).toEqual([]);
  });

  // ---------------------------------------------------------------------------------------------
  // What the launcher sees of the run (R19, R20)
  // ---------------------------------------------------------------------------------------------

  test("a launcher reads their own run projected; another user's run is 404", async ({ request }) => {
    const own = await repRun(request, sendQuote.id);
    const read = await call(request, rep, 'GET', `/api/flow-runs/${own.id}`);
    expect(read.status, show(read)).toBe(200);
    expectProjected(read.body.data, repId, repQuote.id);
    expect(json(json(read.body.data).attributes).status).toBe('SUCCEEDED');

    const byAdmin = await launchOn(request, admin, sendQuote.id, onQuote(repQuote), { input: { message: 'admin' } });
    expect(byAdmin.status, show(byAdmin)).toBe(201);
    const adminRun = await finishedRun(request, admin, resourceOf(byAdmin).id);
    expectError(await call(request, rep, 'GET', `/api/flow-runs/${adminRun.id}`), 404, 'NOT_FOUND');
    expectError(await call(request, support, 'GET', `/api/flow-runs/${own.id}`), 404, 'NOT_FOUND');
    expectError(await call(request, rep, 'GET', `/api/flow-runs/${UNKNOWN_ID}`), 404, 'NOT_FOUND');
  });

  test('a launcher still cannot read steps, signals or the run list', async ({ request }) => {
    const own = await repRun(request, sendQuote.id);
    expectError(await call(request, rep, 'GET', `/api/flow-runs/${own.id}/steps`), 403, 'FORBIDDEN');
    expectError(await call(request, rep, 'GET', `/api/flow-runs/${own.id}/signals`), 403, 'FORBIDDEN');
    expectError(await call(request, rep, 'GET', '/api/flow-runs'), 403, 'FORBIDDEN');
    expectError(await call(request, rep, 'GET', `/api/flow-runs?filter[flow]=${sendQuote.id}`), 403, 'FORBIDDEN');
  });

  test("the quote's readers see the launched run on its timeline", async ({ request }) => {
    const own = await repRun(request, sendQuote.id);
    const timeline = `/api/flow-runs?filter[collection]=${quotes.name}&filter[record]=${repQuote.id}&sort=-queuedAt`;
    for (const reader of [support, rep]) {
      const seen = await call(request, reader, 'GET', timeline);
      expect(seen.status, show(seen)).toBe(200);
      const row = (Array.isArray(seen.body.data) ? seen.body.data : []).map(json).find((item) => item.id === own.id);
      expect(row, `${reader.label} sees the run in ${show(seen)}`).toBeDefined();
      expectProjected(row, repId, repQuote.id);
    }
  });

  // ---------------------------------------------------------------------------------------------
  // Agents (R8, R21–R23): kn-mcp acting for each user, with their PAT
  // ---------------------------------------------------------------------------------------------

  test.describe('kn-mcp', () => {
    let installed = false;

    test.beforeAll(async ({ request }) => {
      installed = await mcpInstalled(request, admin);
      if (!installed) return;
      // The route needs KN_MCP__USE (spec p5/14 C7); the built-in profiles have it, these do not.
      for (const profile of [repProfile, supportProfile]) await grantSystem(request, profile, 'KN_MCP__USE');
    });

    /** The caller's catalog once their grant has reached the route. */
    async function toolsOf(request: APIRequestContext, client: Client, accept: (tools: Tool[]) => boolean = () => true): Promise<Tool[]> {
      const tools = await until(() => catalog(request, client), (listed) => listed !== null && accept(listed), 30_000);
      expect(tools, `${client.label}'s kn-mcp catalog`).not.toBeNull();
      return tools as Tool[];
    }

    test("(kn-mcp) a sales rep's agent sees describe_flow and run_flow with send-quote only, and run_flow answers the projected run", async ({ request }) => {
      test.skip(!installed, 'kn-mcp is not installed in tenant A (acceptance/gate/fixtures.sh step 9)');
      const tools = await toolsOf(request, rep, (listed) => listed.some((tool) => tool.name === 'run_flow'));
      const names = tools.map((tool) => tool.name);
      expect(names).toContain('describe_flow');
      expect(names).toContain('run_flow');
      expect(names).not.toContain('get_flow_run');
      expect(names).not.toContain('list_flow_runs');
      expect(enumOf(tools, 'run_flow', 'flow')).toEqual([sendQuote.attributes.name]);
      expect(enumOf(tools, 'describe_flow', 'flow')).toEqual([sendQuote.attributes.name]);

      const described = JSON.stringify(documentOf(await callTool(request, rep, 'describe_flow', { flow: sendQuote.attributes.name })));
      expect(described).toContain('Send quote');
      expect(described).toContain(quotes.name);
      expect(described).toContain('"message"');
      for (const hidden of ['launchers', 'startAt', 'runAs']) expect(described, `describe_flow serves no ${hidden}`).not.toContain(hidden);

      const document = documentOf(
        await callTool(request, rep, 'run_flow', {
          flow: sendQuote.attributes.name,
          record: { collection: quotes.name, id: repQuote.id },
          input: { message: 'from the agent' },
          waitSeconds: 20,
        }),
      );
      expectProjected(document.data, repId, repQuote.id);
      const run = json(document.data);
      expect(json(run.attributes).status, JSON.stringify(run)).toBe('SUCCEEDED');

      // The run is the rep's, through kn-mcp.
      const stored = await finishedRun(request, admin, String(run.id));
      expect(stored.attributes.actorSource).toBe('CALLER');
      expect(relatedId(stored, 'actor')).toBe(repId);
      const via = relatedId(stored, 'actorVia') ?? stored.attributes.actorVia;
      expect(via, JSON.stringify(stored)).toBeTruthy();
    });

    test("(kn-mcp) a support agent's catalog has no flow tools", async ({ request }) => {
      test.skip(!installed, 'kn-mcp is not installed in tenant A (acceptance/gate/fixtures.sh step 9)');
      const names = (await toolsOf(request, support)).map((tool) => tool.name);
      for (const name of FLOW_TOOLS) expect(names, name).not.toContain(name);
      expect(names, 'the catalog answered').toContain('search');
    });
  });
});
