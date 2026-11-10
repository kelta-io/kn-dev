/**
 * P3.14 — inbound webhooks: flows started by Standard Webhooks deliveries
 * (spec: kn-dev/specs/p3/14-webhooks.md, §6).
 *
 * Kelta Next only. Black-box through `/api/trigger-types`, `/api/credential-types`,
 * `/api/credentials`, `/api/flows`, `/api/flow-runs` and the receiver `POST /<slug>/hooks/<flow>`.
 * Status (2026-11-09): slice p3/14 is built; the 11 cases passed twice with `KN_PHASE=3` on a local
 * all-in-one test stack built with the slice's kn-core. Environment: support/api.ts.
 *
 * Each case makes its own secret and signs its deliveries (support/webhooks.ts). It deletes the
 * flows it created, then their credentials (a referenced credential cannot be deleted first); runs
 * stay until retention.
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
  uniqueName,
  until,
  update,
  type Client,
  type Resource,
} from '../support/api';
import { createFlow, finishedRun, postFlow, relatedId } from '../support/flows';
import { forSlice } from '../support/slices';
import { createCredential, deleteCredential } from '../support/vault';
import {
  MAX_BODY_BYTES,
  TOLERANCE_SECONDS,
  WEBHOOK_SECRET_TYPE,
  deliver,
  newDeliveryId,
  newSecret,
  nowSeconds,
  signature,
  sizedBody,
  type HookResult,
} from '../support/webhooks';

/** How long a case waits after its last expected run before it says no other run started. */
const SETTLE_MS = 5000;

interface Hook {
  readonly flow: Resource;
  readonly credential: Resource;
  readonly name: string;
  readonly secret: string;
}

function flowName(): string {
  return uniqueName('acc-hook').replace(/_/g, '-');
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

function webhookIdOf(run: Resource): unknown {
  const trigger = run.attributes.trigger;
  return isRecord(trigger) ? trigger.webhookId : undefined;
}

/** The runs of `flowId` started by the delivery `webhookId`. */
async function runsFor(request: APIRequestContext, flowId: string, webhookId: string): Promise<Resource[]> {
  const listed = await call(request, admin, 'GET', `/api/flow-runs?filter[flow]=${flowId}&page[size]=100`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).filter((run) => webhookIdOf(run) === webhookId);
}

/** Waits for the one run of `flowId` started by `webhookId`, and returns it final. */
async function deliveredRun(request: APIRequestContext, flowId: string, webhookId: string): Promise<Resource> {
  const runs = await until(() => runsFor(request, flowId, webhookId), (found) => found.length > 0, RUN_WAIT_MS);
  expect(runs, `a run of flow ${flowId} for delivery ${webhookId}`).toHaveLength(1);
  return finishedRun(request, admin, runs[0].id);
}

function expectAccepted(result: HookResult): void {
  expect(result.status, result.text).toBe(202);
  expect(result.text, 'a 202 has no body').toBe('');
}

function expectProblem(result: HookResult, status: number): Record<string, unknown> {
  expect(result.status, result.text).toBe(status);
  expect(result.headers['content-type'] ?? '').toContain('application/problem+json');
  const problem = JSON.parse(result.text) as Record<string, unknown>;
  expect(problem.status).toBe(status);
  expect(problem.type).toBe('about:blank');
  if (status === 401) expect(result.headers['www-authenticate']).toBe('StandardWebhooks');
  return problem;
}

test.describe('P3.14 inbound webhooks', forSlice('p3/14'), () => {
  const flows: string[] = [];
  const credentials: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of flows.splice(0)) {
      await update(request, admin, `/api/flows/${id}`, 'flows', id, { active: false });
      await until(
        () => call(request, admin, 'DELETE', `/api/flows/${id}`),
        (result) => result.status !== 409,
        RUN_WAIT_MS,
      );
    }
    for (const id of credentials.splice(0)) await deleteCredential(request, admin, id);
  });

  /** A webhook secret credential bound to `flow`; `secret` null leaves it without one. */
  async function secretFor(request: APIRequestContext, flow: string, secret: string | null): Promise<Resource> {
    const credential = await createCredential(request, admin, {
      credentialType: WEBHOOK_SECRET_TYPE,
      properties: { flow },
      ...(secret === null ? {} : { secret: { key: secret } }),
    });
    credentials.push(credential.id);
    return credential;
  }

  /** A webhook flow with its own bound secret. */
  async function webhookFlow(request: APIRequestContext, attributes: Record<string, unknown> = {}): Promise<Hook> {
    const name = flowName();
    const secret = newSecret();
    const credential = await secretFor(request, name, secret);
    const flow = await createFlow(request, admin, {
      name,
      trigger: { type: 'webhook', config: { secret: credential.attributes.name } },
      runAs: await ownEmail(request, admin),
      ...attributes,
    });
    flows.push(flow.id);
    return { flow, credential, name, secret };
  }

  test('the webhook trigger type names a webhook secret and needs a run-as user', async ({ request }) => {
    // C1
    const listed = await call(request, admin, 'GET', '/api/trigger-types?filter[key]=webhook');
    expect(listed.status, show(listed)).toBe(200);
    const [entry] = resourcesOf(listed);
    expect(entry, 'the webhook trigger type is in the catalog').toBeDefined();
    expect(entry.attributes.requiresRunAs).toBe(true);
    const config = entry.attributes.configSchema as Record<string, unknown>;
    expect(config.required).toEqual(['secret']);
    expect(config.additionalProperties).toBe(false);
    const secret = JSON.stringify((config.properties as Record<string, unknown>).secret);
    expect(secret, 'secret names a credential').toContain('credentials');
    expect(secret, 'of the webhook-secret type').toContain(WEBHOOK_SECRET_TYPE);
  });

  test('the webhook-secret credential type binds its secret to a flow', async ({ request }) => {
    // C2
    const listed = await call(request, admin, 'GET', '/api/credential-types');
    expect(listed.status, show(listed)).toBe(200);
    const found = resourcesOf(listed).find((type) => type.attributes.key === WEBHOOK_SECRET_TYPE);
    expect(found, 'the webhook-secret type is in the catalog').toBeDefined();
    const entry = found as Resource;
    expect(entry.attributes.testable).toBe(false);
    expect(entry.attributes.scopes).toEqual(['tenant']);
    const properties = entry.attributes.propertiesSchema as Record<string, unknown>;
    expect(properties.required).toEqual(['flow']);
    expect((properties.properties as Record<string, Record<string, unknown>>).flow['x-kn-secret-binding']).toBe(true);
    const secret = entry.attributes.secretSchema as Record<string, unknown>;
    expect(secret.required).toEqual(['key']);
  });

  test('a signed delivery starts the flow with its body as input', async ({ request }) => {
    // R1, R2, R3, C9, C12, C14
    const hook = await webhookFlow(request);
    const body = { order: { id: 'A-1', amount: 42 }, note: 'ünïcode ✓' };
    const timestamp = nowSeconds();
    const result = await deliver(request, admin, hook.name, hook.secret, { body: JSON.stringify(body), timestamp });
    expectAccepted(result);

    const run = await deliveredRun(request, hook.flow.id, result.id);
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
    expect(run.attributes.input).toEqual(body);
    const trigger = run.attributes.trigger as Record<string, unknown>;
    expect(trigger.type).toBe('webhook');
    expect(trigger.webhookId).toBe(result.id);
    expect(Date.parse(String(trigger.sentAt))).toBe(timestamp * 1000);
    expect(Number.isNaN(Date.parse(String(trigger.receivedAt))), 'receivedAt is a time').toBe(false);
    expect(run.attributes.actorSource).toBe('RUN_AS');
    expect(relatedId(run, 'actor')).toBe(await ownId(request, admin));

    const read = await call(request, admin, 'GET', `/api/flows/${hook.flow.id}`);
    expect(String(resourceOf(read).attributes.webhookUrl)).toMatch(new RegExp(`/hooks/${hook.name}$`));
    const manual = await createFlow(request, admin, {});
    flows.push(manual.id);
    expect(manual.attributes.webhookUrl ?? null, 'a flow that is not a webhook flow has no URL').toBeNull();
  });

  test('a redelivered webhook id starts no second run', async ({ request }) => {
    // C10: a sender's retry keeps its id and signs again with a new timestamp
    const hook = await webhookFlow(request);
    const id = newDeliveryId();
    const body = JSON.stringify({ attempt: 'same' });
    expectAccepted(await deliver(request, admin, hook.name, hook.secret, { id, body }));
    await sleep(1100);
    expectAccepted(await deliver(request, admin, hook.name, hook.secret, { id, body }));

    await deliveredRun(request, hook.flow.id, id);
    await sleep(SETTLE_MS);
    expect(await runsFor(request, hook.flow.id, id), 'one delivery id, one run').toHaveLength(1);
  });

  test('a rotated secret verifies a delivery signed with both', async ({ request }) => {
    // C8, D7: several v1 signatures; any one that matches authenticates
    const hook = await webhookFlow(request);
    const id = newDeliveryId();
    const timestamp = nowSeconds();
    const body = JSON.stringify({ rotated: true });
    const both = `${signature(newSecret(), id, timestamp, body)} ${signature(hook.secret, id, timestamp, body)}`;
    expectAccepted(await deliver(request, admin, hook.name, hook.secret, { id, timestamp, body, signatureHeader: both }));
    await deliveredRun(request, hook.flow.id, id);
  });

  test('a replaced secret refuses deliveries signed with the old one', async ({ request }) => {
    // C2, D7: the vault holds one key; rotation without the sender's overlap refuses the old one
    const hook = await webhookFlow(request);
    const replacement = newSecret();
    const id = hook.credential.id;
    const replaced = await update(request, admin, `/api/credentials/${id}`, 'credentials', id, { secret: { key: replacement } });
    expect(replaced.status, show(replaced)).toBe(200);
    expectProblem(await deliver(request, admin, hook.name, hook.secret, { body: '{}' }), 401);
    const current = await deliver(request, admin, hook.name, replacement, { body: '{}' });
    expectAccepted(current);
    await deliveredRun(request, hook.flow.id, current.id);
  });

  test('every unauthenticated delivery answers the same 401', async ({ request }) => {
    // C8, C11, R4
    const hook = await webhookFlow(request);
    const inactive = await webhookFlow(request, { active: false });
    const manual = await createFlow(request, admin, { name: flowName() });
    flows.push(manual.id);
    const body = JSON.stringify({ hello: 'world' });
    const stale = nowSeconds() - TOLERANCE_SECONDS - 30;
    const ahead = nowSeconds() + TOLERANCE_SECONDS + 30;
    const id = newDeliveryId();
    const timestamp = nowSeconds();
    const truncated = Buffer.from(signature(hook.secret, id, timestamp, body).slice('v1,'.length), 'base64')
      .subarray(0, 16)
      .toString('base64');

    const refused: [string, HookResult][] = [
      ['a wrong secret', await deliver(request, admin, hook.name, newSecret(), { body })],
      ['no signature', await deliver(request, admin, hook.name, hook.secret, { body, without: ['webhook-signature'] })],
      ['no id', await deliver(request, admin, hook.name, hook.secret, { body, without: ['webhook-id'] })],
      ['no timestamp', await deliver(request, admin, hook.name, hook.secret, { body, without: ['webhook-timestamp'] })],
      ['a stale timestamp', await deliver(request, admin, hook.name, hook.secret, { body, timestamp: stale })],
      ['a future timestamp', await deliver(request, admin, hook.name, hook.secret, { body, timestamp: ahead })],
      [
        'a body other than the one signed',
        await deliver(request, admin, hook.name, hook.secret, {
          id,
          body: JSON.stringify({ hello: 'mallory' }),
          signatureHeader: signature(hook.secret, id, nowSeconds(), body),
        }),
      ],
      ['a signature of another version', await deliver(request, admin, hook.name, hook.secret, { body, signatureHeader: 'v1a,AAAA' })],
      [
        'the first half of the right signature',
        await deliver(request, admin, hook.name, hook.secret, { id, timestamp, body, signatureHeader: `v1,${truncated}` }),
      ],
      ['an id outside its grammar', await deliver(request, admin, hook.name, hook.secret, { id: 'msg.1', body })],
      ['two ids joined by a comma', await deliver(request, admin, hook.name, hook.secret, { id: 'msg_a, msg_b', body })],
      ['an unknown flow', await deliver(request, admin, flowName(), hook.secret, { body })],
      ['an inactive flow', await deliver(request, admin, inactive.name, inactive.secret, { body })],
      ['a flow that is not a webhook flow', await deliver(request, admin, String(manual.attributes.name), hook.secret, { body })],
    ];
    const [, first] = refused[0];
    for (const [why, result] of refused) {
      expectProblem(result, 401);
      expect(result.text, `${why}: the same body as every other refusal`).toBe(first.text);
      expect(result.headers['content-type'], `${why}: the same content type`).toBe(first.headers['content-type']);
    }

    await sleep(SETTLE_MS);
    for (const flow of [hook.flow.id, inactive.flow.id]) {
      const listed = await call(request, admin, 'GET', `/api/flow-runs?filter[flow]=${flow}`);
      expect(resourcesOf(listed), 'no refused delivery started a run').toHaveLength(0);
    }
  });

  test('a body that is not JSON is 415, one over the cap 413, one at the cap runs', async ({ request }) => {
    // C7: checks of the request alone come first, the same for a known and an unknown flow
    const hook = await webhookFlow(request);
    const answers: number[] = [];
    for (const name of [hook.name, flowName()]) {
      const text = await deliver(request, admin, name, hook.secret, { body: 'hello', contentType: 'text/plain' });
      expectProblem(text, 415);
      const compressed = await deliver(request, admin, name, hook.secret, { body: '{}', extra: { 'Content-Encoding': 'gzip' } });
      expectProblem(compressed, 415);
      const large = await deliver(request, admin, name, hook.secret, { body: sizedBody(MAX_BODY_BYTES + 1) });
      expectProblem(large, 413);
      answers.push(text.status, compressed.status, large.status);
    }
    expect(answers).toEqual([415, 415, 413, 415, 415, 413]);

    const atCap = await deliver(request, admin, hook.name, hook.secret, { body: sizedBody(MAX_BODY_BYTES) });
    expectAccepted(atCap);
    const run = await deliveredRun(request, hook.flow.id, atCap.id);
    expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
  });

  test('a signed body outside the input schema is 400 at its pointer', async ({ request }) => {
    // C9, C11; authentication comes first
    const hook = await webhookFlow(request, {
      inputSchema: { type: 'object', required: ['orderId'], properties: { orderId: { type: 'string' } } },
    });
    const wrongType = expectProblem(
      await deliver(request, admin, hook.name, hook.secret, { body: JSON.stringify({ orderId: 5 }) }),
      400,
    );
    expect(wrongType.errors).toContainEqual({ pointer: '/orderId', code: 'type' });
    expectProblem(await deliver(request, admin, hook.name, hook.secret, { body: '[1, 2]' }), 400);
    expectProblem(await deliver(request, admin, hook.name, newSecret(), { body: JSON.stringify({ orderId: 5 }) }), 401);

    const valid = await deliver(request, admin, hook.name, hook.secret, { body: JSON.stringify({ orderId: 'A-2' }) });
    expectAccepted(valid);
    await deliveredRun(request, hook.flow.id, valid.id);
  });

  test('a webhook flow needs an active secret bound to it', async ({ request }) => {
    // C3
    const runAs = await ownEmail(request, admin);
    const pointer = '/data/attributes/trigger/config/secret';

    const other = await createCredential(request, admin, {});
    credentials.push(other.id);
    expectError(
      await postFlow(request, admin, { name: flowName(), runAs, trigger: { type: 'webhook', config: { secret: other.attributes.name } } }),
      400,
      'reference',
      pointer,
    );

    const name = flowName();
    const elsewhere = await secretFor(request, flowName(), newSecret());
    expectError(
      await postFlow(request, admin, { name, runAs, trigger: { type: 'webhook', config: { secret: elsewhere.attributes.name } } }),
      400,
      'webhookSecretUnavailable',
      pointer,
    );

    const empty = await secretFor(request, name, null);
    expectError(
      await postFlow(request, admin, { name, runAs, trigger: { type: 'webhook', config: { secret: empty.attributes.name } } }),
      400,
      'webhookSecretUnavailable',
      pointer,
    );

    const hook = await webhookFlow(request);
    const id = hook.credential.id;
    expectError(await update(request, admin, `/api/credentials/${id}`, 'credentials', id, { active: false }), 409, 'IN_USE');
  });

  test("another tenant's slug never reaches this tenant's flow", async ({ request }) => {
    // C6, C8: the slug picks the tenant; tenant B has no flow of that name
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const hook = await webhookFlow(request);
    const result = await deliver(request, other, hook.name, hook.secret, { body: '{}' });
    expectProblem(result, 401);
    await sleep(SETTLE_MS);
    expect(await runsFor(request, hook.flow.id, result.id), "a delivery to tenant B starts no run of tenant A").toHaveLength(0);
  });
});
