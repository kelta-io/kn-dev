/**
 * P3.09 — event triggers: flows started by catalog events on `KELTA_EVENTS`
 * (spec: kn-dev/specs/p3/09-event-triggers.md, §6).
 *
 * Kelta Next only. Black-box through `/api/trigger-types`, `/api/event-types`, `/api/flows`,
 * `/api/flow-runs` and `/api/credentials`. Status (2026-11-09): written with the spec, not yet
 * run; every case skips until slice p3/09 is built. Environment: support/api.ts.
 *
 * The cases cause `vault-credential.created` by creating a credential (slice p3/05). Other cases
 * may create credentials at the same time, so a case finds its runs by the credential's id in
 * `$.input.target.id`. Each case deletes the credentials and flows it created; runs stay until
 * retention.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  RUN_WAIT_MS,
  admin,
  call,
  expectError,
  isRecord,
  need,
  resourceOf,
  resourcesOf,
  show,
  sleep,
  tenantB,
  until,
  update,
  type Client,
  type Resource,
} from '../support/api';
import { createFlow, finishedRun, launch, postFlow, relatedId } from '../support/flows';
import { forSlice } from '../support/slices';
import { createCredential, deleteCredential } from '../support/vault';
import { storedId } from '../../support/wire';

/** The event every case causes (spec C2's triggerable set). */
const CREATED = 'vault-credential.created';

/** Spec C2: the entries Phase 3 marks triggerable. */
const TRIGGERABLE = [
  'user.profile-changed',
  'user.status-changed',
  'account.locked',
  'token.reuse-detected',
  'pat.created',
  'pat.revoked',
  'vault-credential.created',
  'vault-credential.deleted',
] as const;

const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

/** How long a case waits after its last expected run before it says no other run started. */
const SETTLE_MS = 5000;

function eventTrigger(event: string): Record<string, unknown> {
  return { type: 'event', config: { event } };
}

async function ownEmail(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return String(resourceOf(me).attributes.email);
}

async function ownId(request: APIRequestContext, client: Client): Promise<string> {
  const me = await call(request, client, 'GET', '/api/me');
  expect(me.status, show(me)).toBe(200);
  return resourceOf(me).id;
}

function targetIdOf(run: Resource): unknown {
  const input = run.attributes.input;
  return isRecord(input) && isRecord(input.target) ? input.target.id : undefined;
}

/** The runs of `flowId` whose input is the event of `credentialId`. */
async function runsFor(request: APIRequestContext, client: Client, flowId: string, credentialId: string): Promise<Resource[]> {
  const listed = await call(request, client, 'GET', `/api/flow-runs?filter[flow]=${flowId}&page[size]=100`);
  expect(listed.status, show(listed)).toBe(200);
  // C7 preserves the event payload and p10/09 R35 retains stored UUIDs in the internal envelope.
  const targetId = storedId('ced', credentialId);
  return resourcesOf(listed).filter((run) => targetIdOf(run) === targetId);
}

/** Waits for the one run of `flowId` started by the event of `credentialId`, and returns it final. */
async function eventRun(request: APIRequestContext, client: Client, flowId: string, credentialId: string): Promise<Resource> {
  const runs = await until(
    () => runsFor(request, client, flowId, credentialId),
    (found) => found.length > 0,
    RUN_WAIT_MS,
  );
  expect(runs, `a run of flow ${flowId} for credential ${credentialId}`).toHaveLength(1);
  return finishedRun(request, client, runs[0].id);
}

/** Deactivates a flow, then deletes it once no run of it is left going. */
async function retire(request: APIRequestContext, client: Client, flowId: string): Promise<void> {
  await update(request, client, `/api/flows/${flowId}`, 'flows', flowId, { active: false });
  await until(
    () => call(request, client, 'DELETE', `/api/flows/${flowId}`),
    (result) => result.status !== 409,
    RUN_WAIT_MS,
  );
}

test.describe('P3.09 event triggers', forSlice('p3/09'), () => {
  const flows: { client: Client; id: string }[] = [];
  const credentials: { client: Client; id: string }[] = [];
  test.afterEach(async ({ request }) => {
    for (const { client, id } of credentials.splice(0)) await deleteCredential(request, client, id);
    for (const { client, id } of flows.splice(0)) await retire(request, client, id);
  });

  async function eventFlow(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<Resource> {
    const flow = await createFlow(request, admin, {
      trigger: eventTrigger(CREATED),
      runAs: await ownEmail(request, admin),
      ...attributes,
    });
    flows.push({ client: admin, id: flow.id });
    return flow;
  }

  async function credentialOf(request: APIRequestContext, client: Client): Promise<Resource> {
    const credential = await createCredential(request, client);
    credentials.push({ client, id: credential.id });
    return credential;
  }

  test('the event trigger type needs a run-as user and names an event type', async ({ request }) => {
    // C1
    const listed = await call(request, admin, 'GET', '/api/trigger-types?filter[key]=event');
    expect(listed.status, show(listed)).toBe(200);
    const [entry] = resourcesOf(listed);
    expect(entry, 'the event trigger type is in the catalog').toBeDefined();
    expect(entry.attributes.requiresRunAs).toBe(true);
    const schema = entry.attributes.configSchema;
    expect(isRecord(schema), 'a config schema').toBe(true);
    const config = schema as Record<string, unknown>;
    expect(config.required).toEqual(['event']);
    expect(config.additionalProperties).toBe(false);
    expect(Object.keys(config.properties as Record<string, unknown>)).toEqual(['event']);
    expect(JSON.stringify((config.properties as Record<string, unknown>).event), 'event names an event-types entry').toContain(
      'event-types',
    );
  });

  test('triggerable event types carry an input schema and a read permission', async ({ request }) => {
    // C2
    const listed = await call(request, admin, 'GET', '/api/event-types?page[size]=200');
    expect(listed.status, show(listed)).toBe(200);
    const byName = new Map(resourcesOf(listed).map((entry) => [String(entry.attributes.name), entry]));
    for (const name of TRIGGERABLE) {
      const attributes = byName.get(name)?.attributes ?? {};
      expect(attributes.triggerable, name).toBe(true);
      expect(attributes.readPermission, name).toBe('MANAGE_USERS');
      expect(isRecord(attributes.inputSchema), `${name} has an input schema`).toBe(true);
      const properties = (attributes.inputSchema as Record<string, unknown>).properties;
      expect(isRecord(properties) ? properties.details : undefined, `${name}: details are the entry's details schema`).toEqual(
        attributes.detailsSchema,
      );
    }
    for (const name of ['sign-in.succeeded', 'access.denied', 'kn.config.changed', 'tenant.created']) {
      const attributes = byName.get(name)?.attributes ?? {};
      expect(attributes.triggerable, name).toBe(false);
      expect(attributes.inputSchema ?? null, name).toBeNull();
    }
  });

  test('an event starts an active flow once with its payload as input', async ({ request }) => {
    // R1, R2, R3, C6, C7, C8
    const flow = await eventFlow(request);
    const credential = await credentialOf(request, admin);

    const run = await eventRun(request, admin, flow.id, credential.id);
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    const trigger = run.attributes.trigger as Record<string, unknown>;
    expect(trigger.type).toBe('event');
    expect(trigger.event).toBe(CREATED);
    expect(String(trigger.eventId)).toMatch(UUID);
    expect(Number.isNaN(Date.parse(String(trigger.occurredAt))), 'occurredAt is a time').toBe(false);
    const input = run.attributes.input as Record<string, unknown>;
    expect(isRecord(input.target) && input.target.id).toBe(storedId('ced', credential.id));
    expect(isRecord(input.details), 'the payload keeps its details').toBe(true);
    expect(run.attributes.actorSource).toBe('RUN_AS');
    expect(relatedId(run, 'actor')).toBe(await ownId(request, admin));
    expect(run.attributes.chainDepth, 'no run caused this event').toBe(0);

    await sleep(SETTLE_MS);
    expect(await runsFor(request, admin, flow.id, credential.id), 'one event, one run').toHaveLength(1);
  });

  test('every active flow on the event starts its own run, an inactive one none', async ({ request }) => {
    // R1, R4, C6
    const first = await eventFlow(request);
    const second = await eventFlow(request);
    const inactive = await eventFlow(request, { active: false });
    const credential = await credentialOf(request, admin);

    const runs = [await eventRun(request, admin, first.id, credential.id), await eventRun(request, admin, second.id, credential.id)];
    const eventIds = runs.map((run) => (run.attributes.trigger as Record<string, unknown>).eventId);
    expect(eventIds[0], 'both runs come from one event').toBe(eventIds[1]);

    await sleep(SETTLE_MS);
    expect(await runsFor(request, admin, inactive.id, credential.id), 'an inactive flow starts no run').toHaveLength(0);
  });

  test('an unknown event type is refused at its pointer', async ({ request }) => {
    // C3
    const result = await postFlow(request, admin, {
      trigger: eventTrigger('acc.no-such-event'),
      runAs: await ownEmail(request, admin),
    });
    expectError(result, 400, 'reference', '/data/attributes/trigger/config/event');
  });

  test('an event type that is not triggerable is refused', async ({ request }) => {
    // C3: a tenant entry that is not triggerable, and a platform entry
    const runAs = await ownEmail(request, admin);
    for (const event of ['sign-in.succeeded', 'tenant.created']) {
      const result = await postFlow(request, admin, { trigger: eventTrigger(event), runAs });
      expectError(result, 400, 'eventNotTriggerable', '/data/attributes/trigger/config/event');
    }
  });

  test('an event flow cannot declare its own input schema', async ({ request }) => {
    // C3
    const result = await postFlow(request, admin, {
      trigger: eventTrigger(CREATED),
      runAs: await ownEmail(request, admin),
      inputSchema: { type: 'object', properties: { amount: { type: 'number' } } },
    });
    expectError(result, 400, 'inputSchemaNotAllowed', '/data/attributes/inputSchema');
  });

  test('an event flow cannot be activated without runAs', async ({ request }) => {
    // C3; spec p3/02 C7 (the trigger type requires a run-as user)
    const refused = await postFlow(request, admin, { trigger: eventTrigger(CREATED), active: true });
    expectError(refused, 400, 'required', '/data/attributes/runAs');

    const created = await postFlow(request, admin, { trigger: eventTrigger(CREATED), active: false });
    expect(created.status, show(created)).toBe(201);
    const flow = resourceOf(created);
    flows.push({ client: admin, id: flow.id });
    const activated = await update(request, admin, `/api/flows/${flow.id}`, 'flows', flow.id, { active: true });
    expectError(activated, 400, 'required', '/data/attributes/runAs');
  });

  test("a launch of an event flow is checked against the event's input schema", async ({ request }) => {
    // C9
    const flow = await eventFlow(request);
    const refused = await launch(request, admin, flow.id, { target: 'not an object' });
    expect(refused.status, show(refused)).toBe(400);
    for (const error of (refused.body.errors as { source?: { pointer?: string } }[] | undefined) ?? []) {
      expect(error.source?.pointer ?? '', 'every error points into the input').toMatch(/^\/data\/attributes\/input(\/|$)/);
    }

    // A real event's payload is a valid input.
    const credential = await credentialOf(request, admin);
    const eventRunOf = await eventRun(request, admin, flow.id, credential.id);
    const launched = await launch(request, admin, flow.id, eventRunOf.attributes.input);
    expect(launched.status, show(launched)).toBe(201);
    const run = await finishedRun(request, admin, resourceOf(launched).id);
    expect(run.attributes.status).toBe('SUCCEEDED');
    expect((run.attributes.trigger as Record<string, unknown>).type).toBe('launch');
  });

  test("another tenant's event starts no run here", async ({ request }) => {
    // R5
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const flow = await eventFlow(request);
    const elsewhere = await credentialOf(request, other);
    const here = await credentialOf(request, admin);

    await eventRun(request, admin, flow.id, here.id);
    await sleep(SETTLE_MS);
    expect(await runsFor(request, admin, flow.id, elsewhere.id), "tenant B's event starts no run of tenant A").toHaveLength(0);
  });
});
