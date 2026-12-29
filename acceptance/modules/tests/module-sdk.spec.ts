/**
 * P4.10 the module SDK: the conformance stub (kn-sdk-rust `kn-module-stub`, built on `kn-module`)
 * installed by URL into the stack and exercised through the platform (kn-dev
 * specs/p4/10-module-sdk.md §6). The protocol checks of a module itself are `kn-conformance`'s
 * (spec C30), which kn-sdk-rust's CI and the gate run; these cases prove that the SDK and the real
 * platform agree on every call and every API the SDK uses.
 *
 * Kelta Next only. The stub is reached through the module fixture's proxy (support/stub.ts, spec
 * C35), so every case skips without `CONFORMANCE_STUB_URL` and until slices p4/01–p4/06 are built.
 * The port case also needs p4/07. One install in `beforeAll`, removed in `afterAll`.
 *
 * Status (2026-11-13): written with the spec, not yet run; every case skips until slice p4/10 is
 * built and the stub is served to the stack.
 *
 * Tokens and secrets are never printed: the hook secret is a registered run secret, and the stub
 * records what it saw without any token (spec C33).
 */
import { createHmac } from 'node:crypto';

import { storedId, wire } from '../../support/wire';

import type { APIRequestContext } from '@playwright/test';

import { admin, call, create, isRecord, resourceOf, show, uniqueName } from '../support/api';
import { awaitRuns, createEventFlow, label, triggerEventOf } from '../support/events';
import { awaitInstall, noticesSettled, patchEnabled } from '../support/installs';
import { checkHealth, createSchedule, deleteSchedule, errorNameOf, outputMember, patchSettings, ranNow, runTask } from '../support/invocation';
import { createTemplate, deleteTemplate, freshKey, freshRecipient } from '../support/ports';
import { openRouteSocket, readStream, routeCall, routeUrl } from '../support/routes';
import { registerSecret } from '../support/run-secrets';
import { forSlice, sliceBuilt } from '../support/slices';
import {
  HOOK_CREDENTIAL,
  HOOK_CREDENTIAL_TYPE,
  ITEMS,
  PINGED,
  SOCKET_PROTOCOL,
  STUB_ID,
  awaitStubCalls,
  installStub,
  proxyStub,
  removeStub,
  stubCalls,
  stubUnavailable,
  stubUrl,
  type StubInstall,
} from '../support/stub';
import { expect, test } from '../support/test';

const tool = (key: string): string => `${STUB_ID}.${key}`;

test.describe('P4.10 the module SDK through the platform', forSlice('p4/10'), () => {
  test.describe.configure({ mode: 'serial' });
  test.skip(
    !['p4/01', 'p4/02', 'p4/03', 'p4/04', 'p4/05', 'p4/06'].every(sliceBuilt),
    'needs slices p4/01–p4/06: the stub declares actions, jobs, subscriptions and routes',
  );

  let context: APIRequestContext | null = null;
  let stub: StubInstall | null = null;
  let hookSecret = '';
  let credentialId: string | null = null;

  test.beforeAll(async ({ playwright, moduleFixture }) => {
    const why = stubUnavailable(moduleFixture);
    test.skip(why !== null, why ?? '');
    test.setTimeout(180_000);
    context = await playwright.request.newContext();
    hookSecret = registerSecret(`kn-canary-${uniqueName('hook').replace(/_/g, '-')}`);
    stub = await installStub(context, admin, proxyStub(moduleFixture));
    // The credential type is the stub's own (its package), so it exists only after the install.
    const created = await create(context, admin, '/api/credentials', 'credentials', {
      name: HOOK_CREDENTIAL,
      credentialType: HOOK_CREDENTIAL_TYPE,
      description: 'Acceptance: the stub webhook secret',
      properties: {},
      secret: { key: hookSecret },
    });
    expect(created.status, show(created)).toBe(201);
    credentialId = resourceOf(created).id;
  });

  test.afterAll(async () => {
    if (context === null) return;
    // The credential first: while it exists, the uninstall plan answers MODULE_ROW_IN_USE for its
    // credential type (spec p4/03 C18) and the stub stays installed.
    if (credentialId !== null) await call(context, admin, 'DELETE', `/api/credentials/${credentialId}`);
    await removeStub(context, admin, stub);
    await context.dispose();
  });

  function installed(): StubInstall {
    expect(stub, 'the stub is installed').not.toBeNull();
    return stub as StubInstall;
  }

  test('the stub installs by URL from its own manifest and acknowledges its installed notice', async ({ request }) => {
    const install = await awaitInstall(request, admin, installed().installId, (a) => a.status === 'active' && noticesSettled(a));
    expect(install.attributes.moduleId).toBe(STUB_ID);
    const notices = await awaitStubCalls(request, admin, 'lifecycle', 'installed');
    expect(notices).toHaveLength(1);
    expect(notices[0].detail.installId).toBe(storedId('tmo', installed().installId));
  });

  test('a call the platform did not sign is refused by the stub with 401', async ({ request }) => {
    const before = await stubCalls(request, admin, 'action', 'echo');
    const answer = await request.fetch(`${stubUrl}/actions/echo`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'Idempotency-Key': crypto.randomUUID() },
      data: JSON.stringify({ callId: crypto.randomUUID(), action: 'echo', parameters: {}, settings: {}, timeoutMs: 1000 }),
      failOnStatusCode: false,
    });
    expect(answer.status()).toBe(401);
    expect((await answer.body()).length).toBe(0);
    expect(await stubCalls(request, admin, 'action', 'echo')).toHaveLength(before.length);
  });

  test("a flow task runs the stub's echo action with its parameters and the install's settings", async ({ request }) => {
    const changed = await patchSettings(request, admin, installed().installId, { greeting: 'bonjour' });
    expect(changed.status, show(changed)).toBe(200);
    const run = await runTask(request, admin, tool('echo'), { parameters: { 'word.$': '$.input.greeting' } }, { greeting: 'salut' });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    const result = outputMember(run, 'result');
    expect(isRecord(result) && result.echo).toEqual({ word: 'salut' });
    expect(isRecord(result) && isRecord(result.settings) && result.settings.greeting).toBe('bonjour');
    const calls = await awaitStubCalls(request, admin, 'action', 'echo');
    expect(calls.at(-1)?.detail.runId).toBe(storedId('frn', run.id));
  });

  test("the stub's business error is caught by its name", async ({ request }) => {
    const run = await runTask(request, admin, tool('fail'), { parameters: {}, catchErrors: ['Stub.Failed'] });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(errorNameOf(run)).toBe('Stub.Failed');
  });

  test("the stub's async action heartbeats and completes its task, and the run continues", async ({ request }) => {
    const run = await runTask(request, admin, tool('slow'), { parameters: {} });
    expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    expect(outputMember(run, 'result')).toEqual({ done: true });
    const heartbeats = await awaitStubCalls(request, admin, 'task', 'slow', (calls) => calls.some((c) => c.detail.heartbeat === true));
    expect(heartbeats.some((c) => c.detail.runId === storedId('frn', run.id))).toBe(true);
  });

  test("a run of the stub's job type reaches its job handler", async ({ request }) => {
    const job = await createSchedule(request, admin, tool('tick'), { n: 7 });
    try {
      const ran = await ranNow(request, admin, job.id);
      expect(ran.attributes.status, JSON.stringify(ran.attributes)).toBe('SUCCEEDED');
      const calls = await awaitStubCalls(request, admin, 'job', 'tick', (found) =>
        found.some((c) => isRecord(c.detail.parameters) && c.detail.parameters.n === 7),
      );
      expect(calls.at(-1)?.idempotencyKey).toBe(storedId('jru', ran.id));
    } finally {
      await deleteSchedule(request, admin, job.id);
    }
  });

  test("a record event reaches the stub's subscription once", async ({ request }) => {
    const name = label('acc-stub-item');
    const created = await create(request, admin, `/api/${ITEMS}`, ITEMS, { label: name });
    expect(created.status, show(created)).toBe(201);
    const id = resourceOf(created).id;
    const delivered = await awaitStubCalls(request, admin, 'event', 'records', (calls) => calls.some((c) => c.detail.recordId === id));
    const mine = delivered.filter((c) => c.detail.recordId === id);
    expect(mine).toHaveLength(1);
    expect(mine[0].detail.change).toBe('created');
    // A later redelivery of the same delivery id would be answered from the stub's answer cache
    // (spec C23); a second record of the same delivery would show it was not.
    expect(new Set(delivered.map((c) => c.idempotencyKey)).size).toBe(delivered.length);
  });

  test('the stub publishes an event that starts a flow, linked to the action run', async ({ request }) => {
    const flow = await createEventFlow(request, admin, PINGED);
    try {
      const run = await runTask(request, admin, tool('publish'), { parameters: {} });
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      const started = await awaitRuns(request, admin, flow.id, 1);
      const published = await awaitStubCalls(request, admin, 'action', 'publish', (calls) => calls.some((c) => c.detail.runId === storedId('frn', run.id)));
      const mine = published.filter((c) => c.detail.runId === storedId('frn', run.id));
      expect(mine).toHaveLength(1);
      // The flow started on the event the stub published, and the SDK sent the action's run as the
      // publish's `run` relationship (spec C24, p4/05 C23): the event's correlation is the launched
      // action run (depth 0), so the run it starts is one deeper (spec p3/09 C10). Without `run` the
      // correlation is the request's id and the depth would be 0.
      const eventId = wire('evt', String(mine[0].detail.eventId));
      expect(started.map(triggerEventOf)).toContain(eventId);
      expect(run.attributes.chainDepth).toBe(0);
      const triggered = started.find((r) => triggerEventOf(r) === eventId);
      expect(triggered?.attributes.chainDepth).toBe(1);
    } finally {
      await call(request, admin, 'DELETE', `/api/flows/${flow.id}`);
    }
  });

  test('a required route on the stub answers through the edge with its caller', async ({ request }) => {
    const answer = await routeCall(request, admin, STUB_ID, '/hello?who=ada');
    expect(answer.status, answer.body.toString()).toBe(200);
    const body = JSON.parse(answer.body.toString()) as Record<string, unknown>;
    expect(body.query).toBe('who=ada');
    expect(isRecord(body.caller) && typeof body.caller.sub).toBe('string');
    expect(isRecord(body.route) && body.route.key).toBe('hello');
  });

  test("the stub's public webhook verifies a signature over the raw body with its credential", async ({ request }) => {
    const raw = Buffer.from([0x7b, 0x22, 0x78, 0x22, 0x3a, 0x22, 0xc3, 0xa9, 0x00, 0xff, 0x22, 0x7d]);
    const signature = createHmac('sha256', hookSecret).update(raw).digest('hex');
    const good = await routeCall(request, admin, STUB_ID, '/hook', {
      method: 'POST',
      token: null,
      headers: { 'Content-Type': 'application/octet-stream', 'Stub-Signature': `sha256=${signature}` },
      body: raw,
    });
    expect(good.status, good.body.toString()).toBe(204);
    const bad = await routeCall(request, admin, STUB_ID, '/hook', {
      method: 'POST',
      token: null,
      headers: { 'Content-Type': 'application/octet-stream', 'Stub-Signature': `sha256=${'0'.repeat(64)}` },
      body: raw,
    });
    expect(bad.status).toBe(400);
  });

  test("the stub's sse route streams its events through the edge", async () => {
    const streamed = await readStream(routeUrl(admin, STUB_ID, '/stream'), admin.token ?? '');
    expect(streamed.status).toBe(200);
    expect(String(streamed.headers['content-type'])).toContain('text/event-stream');
    const text = streamed.chunks.map((c) => c.text).join('');
    for (const n of [1, 2, 3]) expect(text).toContain(`data: ${n}`);
  });

  test("the stub's ws route echoes through the edge with its subprotocol", async () => {
    const socket = await openRouteSocket(routeUrl(admin, STUB_ID, '/socket'), admin.token ?? '', [SOCKET_PROTOCOL]);
    try {
      expect(socket.status).toBe(101);
      expect(socket.headers['sec-websocket-protocol']).toBe(SOCKET_PROTOCOL);
      socket.sendText('ping-17');
      const frame = await socket.next();
      expect(frame.payload.toString()).toBe('ping-17');
      socket.close(1000);
    } finally {
      socket.destroy();
    }
  });

  test('an on-demand health check reaches the stub without a token', async ({ request }) => {
    const checked = await checkHealth(request, admin, installed().installId);
    expect(checked.status, show(checked)).toBe(201);
    expect(resourceOf(checked).attributes.healthy).toBe(true);
    expect(resourceOf(checked).attributes.status).toBe(200);
  });

  test("the stub's notify action reaches kn-notify through a port call", async ({ request }) => {
    test.skip(!sliceBuilt('p4/07'), 'needs slice p4/07: ports and kn-notify on module v2');
    const key = freshKey();
    const templateId = await createTemplate(request, admin, key);
    try {
      const run = await runTask(request, admin, tool('notify'), {
        parameters: { to: freshRecipient(), templateKey: key, variables: { name: 'Ada' } },
      });
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      const result = outputMember(run, 'result');
      expect(isRecord(result) && typeof result.id).toBe('string');
      expect(isRecord(result) && result.replayed).toBe(false);
    } finally {
      await deleteTemplate(request, admin, templateId);
    }
  });

  test("disable then enable reaches the stub's lifecycle handler, with a token on enabled only", async ({ request }) => {
    const { installId } = installed();
    const before = await stubCalls(request, admin, 'lifecycle', 'enabled');
    for (const enabled of [false, true]) {
      const changed = await patchEnabled(request, admin, installId, enabled);
      expect(changed.status, show(changed)).toBe(200);
      await awaitInstall(request, admin, installId, (a) => a.status === (enabled ? 'active' : 'disabled') && noticesSettled(a));
    }
    // The stub writes a record only when the notice carries a token (spec C22, C33): `enabled`
    // does, `disabled` does not.
    const enabled = await awaitStubCalls(request, admin, 'lifecycle', 'enabled', (calls) => calls.length > before.length);
    expect(enabled.length).toBe(before.length + 1);
    expect(await stubCalls(request, admin, 'lifecycle', 'disabled')).toHaveLength(0);
  });
});
