/**
 * P4.04 invocation: module actions in flows, async tasks, module jobs, settings, credential reads
 * and health (kn-dev specs/p4/04-invocation.md §6).
 *
 * Kelta Next only. Every case installs a fixture module by URL, so it also needs slices p4/01–03.
 * A case serves `actions/<key>`, `jobs/<key>` and `health` in its install's space and checks what
 * the fixture received: each call signed (support/module-call.ts, M1–M12).
 *
 * Status (2026-11-12): written with the spec, not yet run; every case skips until slice p4/04 is
 * built. The isolation case needs `TENANT_B_*`.
 *
 * Tokens and secrets are never printed: a principal token is used only as a client's bearer, and a
 * credential's secret is a registered run secret compared by equality.
 */
import { storedId, wire } from '../../support/wire';
import type { APIRequestContext } from '@playwright/test';

import { admin, call, create, expectError, isRecord, need, resourceOf, show, tenantB, uniqueName, type Client } from '../support/api';
import {
  awaitNotice,
  baseUrlOf,
  blockersOf,
  dropVersionQuietly,
  planOf,
  section,
  setInstallEnabled,
  storeVersion,
  uninstallModule,
  type Finding,
  type FixtureInstall,
} from '../support/installs';
import {
  HEALTHY,
  TASKS,
  actionCallsOf,
  answer,
  awaitCalls,
  awaitHealth,
  bodyOf,
  cancelRun,
  checkHealth,
  completeTask,
  createFlow,
  createSchedule,
  deleteFlow,
  deleteSchedule,
  errorNameOf,
  healthCallsOf,
  heartbeat,
  installInvocation,
  jobCallsOf,
  jobTypeRow,
  launched,
  output,
  outputMember,
  patchSettings,
  principalOf,
  publishInvocation,
  qualified,
  ranNow,
  readCredential,
  runIn,
  runTask,
  schedulesNamed,
  taskFlow,
  taskOf,
  toolRow,
  type ModuleSpec,
} from '../support/invocation';
import { moduleIssuer, principalTokenOf, readJwks, verifyCall } from '../support/module-call';
import type { FixtureSpace, ModuleFixture, RecordedRequest } from '../support/module-fixture.mjs';
import { moduleId } from '../support/modules';
import { principalClient } from '../support/principals';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';

/** M1–M12 on one call the fixture received; returns its claims. */
async function claimsOf(request: APIRequestContext, fixture: ModuleFixture, space: FixtureSpace, received: RecordedRequest): Promise<Record<string, unknown>> {
  const jwks = await readJwks(request);
  expect(jwks.status).toBe(200);
  const verdict = verifyCall(received, {
    issuer: moduleIssuer(),
    audience: baseUrlOf(space),
    origin: fixture.origin,
    keys: jwks.keys,
    now: Math.floor(received.at / 1000),
  });
  expect(verdict.ok, `${received.method} ${received.path}: ${JSON.stringify(verdict)}`).toBe(true);
  return verdict.ok ? verdict.claims : {};
}

function expectFinding(found: readonly Finding[], code: string, where: Partial<Finding> = {}): void {
  const match = found.find(
    (finding) =>
      finding.code === code &&
      (where.pointer === undefined || finding.pointer === where.pointer) &&
      (where.meta === undefined || Object.entries(where.meta).every(([key, value]) => finding.meta?.[key] === value)),
  );
  expect(match, `${code} ${JSON.stringify(where)} in ${JSON.stringify(found)}`).toBeDefined();
}

/** Stores the version `declared` describes and plans its install; the caller drops `versionId`. */
async function planned(request: APIRequestContext, fixture: ModuleFixture, declared: ModuleSpec) {
  const versionId = await storeVersion(request, admin, publishInvocation(fixture, declared));
  return { versionId, plan: await planOf(request, admin, { operation: 'install', versionId }) };
}

/** Installs a module with one action `key` (and what `more` adds), served from a fresh space. */
async function withAction(
  request: APIRequestContext,
  fixture: ModuleFixture,
  key: string,
  more: Partial<ModuleSpec> = {},
): Promise<{ install: FixtureInstall; space: FixtureSpace; tool: string }> {
  const space = fixture.space(key);
  const id = more.id ?? moduleId();
  const install = await installInvocation(request, admin, fixture, { space, id, actions: [{ key }], ...more });
  return { install, space, tool: qualified(id, key) };
}

/** A credential of tenant A named `name`, bound to api.github.com; returns its id and secret. */
async function githubCredential(request: APIRequestContext, name: string): Promise<{ id: string; token: string }> {
  const token = registerSecret(`kn-canary-${uniqueName('secret').replace(/_/g, '-')}`);
  const created = await create(request, admin, '/api/credentials', 'credentials', {
    name,
    credentialType: 'github-token',
    description: 'Acceptance credential',
    properties: { apiBaseUrl: 'https://api.github.com', repository: 'example/config' },
    secret: { token },
  });
  expect(created.status, show(created)).toBe(201);
  return { id: resourceOf(created).id, token };
}

function credentialName(): string {
  return uniqueName('acc-cred').replace(/_/g, '-');
}

/** The principal of an install, from the token its `installed` notice carried. */
async function principalFor(space: FixtureSpace): Promise<Client> {
  const notice = await awaitNotice(space, (candidate) => candidate.event === 'installed');
  expect(notice.token, 'the installed notice carries Kn-Access-Token').not.toBeNull();
  return principalClient(admin.base, notice.token as string);
}

test.describe('P4.04 the plan', forSlice('p4/04'), () => {
  test('an action without its flow-tools row blocks the plan', async ({ request, moduleFixture }) => {
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('no-row'),
      actions: [{ key: 'ping' }],
      tools: [],
    });
    try {
      expectFinding(blockersOf(plan), 'MODULE_TOOL_MISSING', { pointer: '/actions/0' });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('a module tool row without its action blocks the plan', async ({ request, moduleFixture }) => {
    const id = moduleId();
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('no-action'),
      id,
      actions: [{ key: 'ping' }],
      tools: [toolRow(id, 'ping'), toolRow(id, 'ghost')],
    });
    try {
      expectFinding(blockersOf(plan), 'MODULE_TOOL_UNDECLARED', { meta: { file: 'records/flow-tools.json', key: qualified(id, 'ghost') } });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test('the plan lists actions, jobs and settings, and the module installs', async ({ request, moduleFixture }) => {
    const space = moduleFixture.space('listed');
    const declared: ModuleSpec = {
      space,
      actions: [{ key: 'ping', timeoutMs: 5000 }, { key: 'ingest', async: { maxDurationSeconds: 600 } }],
      jobs: [{ key: 'nightly' }],
      settings: [{ key: 'region', displayName: 'Region', schema: { type: 'string', enum: ['eu', 'us'] }, default: 'eu' }],
    };
    const { versionId, plan } = await planned(request, moduleFixture, declared);
    let install: FixtureInstall | null = null;
    try {
      expect(blockersOf(plan), show(plan)).toEqual([]);
      const capabilities = section(plan, 'consent').capabilities;
      expect(capabilities).toEqual(
        expect.arrayContaining([
          expect.objectContaining({ kind: 'action', key: 'ping', timeoutMs: 5000 }),
          expect.objectContaining({ kind: 'action', key: 'ingest', async: true }),
          expect.objectContaining({ kind: 'job', key: 'nightly' }),
        ]),
      );
      expect(resourceOf(plan).attributes.settings).toEqual([expect.objectContaining({ key: 'region', default: 'eu' })]);
      install = await installInvocation(request, admin, moduleFixture, { ...declared, space: moduleFixture.space('listed-2') });
    } finally {
      await uninstallModule(request, admin, install);
      await dropVersionQuietly(request, admin, versionId);
    }
  });

  test("a packaged schedule of another owner's job type blocks the plan", async ({ request, moduleFixture }) => {
    const { versionId, plan } = await planned(request, moduleFixture, {
      space: moduleFixture.space('schedule'),
      jobs: [{ key: 'nightly' }],
      schedules: [{ name: 'acc-not-own', jobType: 'core.job-runs.retention', cron: '17 3 * * *' }],
    });
    try {
      expectFinding(blockersOf(plan), 'MODULE_SCHEDULE_NOT_OWN', { meta: { file: 'records/scheduled-jobs.json', key: 'acc-not-own' } });
    } finally {
      await dropVersionQuietly(request, admin, versionId);
    }
  });
});

test.describe('P4.04 actions', forSlice('p4/04'), () => {
  test("a flow task calls the module's action, signed, with its parameters and settings", async ({ request, moduleFixture }) => {
    const { install, space, tool } = await withAction(request, moduleFixture, 'ping', {
      settings: [{ key: 'region', displayName: 'Region', schema: { type: 'string' }, default: 'eu' }],
    });
    try {
      space.serve('actions/ping', output({ pong: true }));
      const run = await runTask(request, admin, tool);
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      expect(outputMember(run, 'result')).toEqual({ pong: true });

      const calls = actionCallsOf(space, 'ping');
      expect(calls).toHaveLength(1);
      const claims = await claimsOf(request, moduleFixture, space, calls[0]);
      expect(claims.sub).toBe(storedId('tmo', install.installId));
      expect(isRecord(claims.caller) && claims.caller.source).toBe('initiator');
      expect(principalTokenOf(calls[0])).not.toBeNull();
      const body = bodyOf(calls[0]);
      expect(body).toMatchObject({ action: 'ping', runId: storedId('frn', run.id), step: 'Call', attempt: 1, parameters: { greeting: 'hi' }, settings: { region: 'eu' } });
      expect(calls[0].headers['idempotency-key']).toBe(body.callId);
      expect(body.task, 'a sync action carries no task').toBeUndefined();
      expect(body.tenantId, 'the tenant is in the assertion, not in the body').toBeUndefined();
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("a module's listed error is caught by its name", async ({ request, moduleFixture }) => {
    const id = moduleId();
    const { install, space, tool } = await withAction(request, moduleFixture, 'find', {
      id,
      tools: [toolRow(id, 'find', { errors: ['Orders.NotFound'] })],
    });
    try {
      space.serve('actions/find', answer({ error: { name: 'Orders.NotFound', cause: 'no order A-17' } }));
      const run = await runTask(request, admin, tool, { catchErrors: ['Orders.NotFound'] });
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      expect(errorNameOf(run)).toBe('Orders.NotFound');
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('an unlisted error, a 4xx and an output outside the schema are States.TaskFailed', async ({ request, moduleFixture }) => {
    const id = moduleId();
    const { install, space, tool } = await withAction(request, moduleFixture, 'strict', {
      id,
      tools: [toolRow(id, 'strict', { outputSchema: { type: 'object', required: ['rows'], properties: { rows: { type: 'integer' } } } })],
    });
    try {
      const answers = [answer({ error: { name: 'Not.Listed' } }), answer({ errors: [{ code: 'BAD' }] }, 400), output({ rows: 'many' })];
      for (const reply of answers) {
        space.serve('actions/strict', reply);
        const run = await runTask(request, admin, tool);
        expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('FAILED');
        expect(errorNameOf(run)).toBe('States.TaskFailed');
      }
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a slow action raises States.Timeout at its timeoutMs', async ({ request, moduleFixture }) => {
    const space = moduleFixture.space('slow');
    const id = moduleId();
    const install = await installInvocation(request, admin, moduleFixture, { space, id, actions: [{ key: 'slow', timeoutMs: 1000 }] });
    try {
      space.serve('actions/slow', { ...output({ late: true }), delayMs: 8000 });
      const started = Date.now();
      const run = await runTask(request, admin, qualified(id, 'slow'));
      expect(errorNameOf(run)).toBe('States.Timeout');
      expect(Date.now() - started, 'the deadline, not the answer, ended the step').toBeLessThan(8000);
      expect(bodyOf(actionCallsOf(space, 'slow')[0]).timeoutMs).toBeLessThanOrEqual(1000);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a 503 is Module.Unavailable, and a retry calls again with a new idempotency key', async ({ request, moduleFixture }) => {
    const { install, space, tool } = await withAction(request, moduleFixture, 'flaky');
    try {
      let seen = 0;
      space.serve('actions/flaky', () => {
        seen += 1;
        return seen === 1 ? { status: 503 } : output({ attempt: seen });
      });
      const run = await runTask(request, admin, tool, {
        retry: [{ errorEquals: ['Module.Unavailable'], maxRetries: 2, intervalSeconds: 1, backoffRate: 1 }],
      });
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      const calls = actionCallsOf(space, 'flaky');
      expect(calls).toHaveLength(2);
      expect(calls[1].headers['idempotency-key']).not.toBe(calls[0].headers['idempotency-key']);
      expect(bodyOf(calls[1]).attempt).toBe(2);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("an action's permission is checked against the run's identity", async ({ request, moduleFixture }) => {
    const id = moduleId();
    // A permission the module defines (spec p4/03 C7): no profile holds it until an admin grants it.
    const permission = `${id.toUpperCase().replace(/-/g, '_')}__RUN`;
    const { install, space, tool } = await withAction(request, moduleFixture, 'guarded', {
      id,
      actions: [{ key: 'guarded', permission }],
      permissions: [{ name: permission, displayName: 'Run the guarded action', category: 'Acceptance', description: 'Acceptance.' }],
    });
    try {
      space.serve('actions/guarded', output({ ran: true }));
      const run = await runTask(request, admin, tool);
      expect(errorNameOf(run)).toBe('Module.Forbidden');
      expect(actionCallsOf(space, 'guarded'), 'the module is not called').toHaveLength(0);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("a disabled install's action is Module.Unavailable and the module is not called", async ({ request, moduleFixture }) => {
    const { install, space, tool } = await withAction(request, moduleFixture, 'off');
    try {
      space.serve('actions/off', output({ ran: true }));
      await setInstallEnabled(request, admin, install, false);
      const run = await runTask(request, admin, tool, { catchErrors: ['Module.Unavailable'] });
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      expect(errorNameOf(run)).toBe('Module.Unavailable');
      expect(actionCallsOf(space, 'off')).toHaveLength(0);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a 202 from an action that is not async is States.TaskFailed', async ({ request, moduleFixture }) => {
    const { install, space, tool } = await withAction(request, moduleFixture, 'eager');
    try {
      space.serve('actions/eager', { status: 202 });
      expect(errorNameOf(await runTask(request, admin, tool))).toBe('States.TaskFailed');
    } finally {
      await uninstallModule(request, admin, install);
    }
  });
});

test.describe('P4.04 async actions', forSlice('p4/04'), () => {
  /** Installs a module with one async action answering `202`, launches a run and waits until it parks. */
  async function parked(request: APIRequestContext, fixture: ModuleFixture, key: string, maxDurationSeconds = 600) {
    const space = fixture.space(key);
    const id = moduleId();
    const install = await installInvocation(request, admin, fixture, { space, id, actions: [{ key, async: { maxDurationSeconds } }] });
    space.serve(`actions/${key}`, { status: 202 });
    const flow = await createFlow(request, admin, taskFlow(qualified(id, key)));
    const runId = await launched(request, admin, flow.id);
    const [received] = await awaitCalls(() => actionCallsOf(space, key));
    return { install, space, flowId: flow.id, runId, received, task: taskOf(received), principal: principalOf(admin, received) };
  }

  async function cleanup(request: APIRequestContext, made: { install: FixtureInstall; flowId: string; runId: string } | null): Promise<void> {
    if (made === null) return;
    await cancelRun(request, admin, made.runId);
    await deleteFlow(request, admin, made.flowId);
    await uninstallModule(request, admin, made.install);
  }

  test('an async action parks the run until the module completes its task', async ({ request, moduleFixture }) => {
    const made = await parked(request, moduleFixture, 'ingest');
    try {
      const waiting = await runIn(request, admin, made.runId, ['WAITING']);
      expect(waiting.attributes.waiting).toMatchObject({ step: expect.anything(), moduleTask: { id: made.task.id } });
      expect(Date.parse(made.task.expiresAt)).toBeGreaterThan(Date.now() + 500_000);

      const read = await call(request, admin, 'GET', `${TASKS}/${wire('mta', made.task.id)}`);
      expect(read.status, show(read)).toBe(200);
      expect(resourceOf(read).attributes).toMatchObject({ action: 'ingest', status: 'PENDING' });

      const done = await completeTask(request, made.principal, made.task.id, { status: 'SUCCEEDED', output: { rows: 42 } });
      expect(done.status, show(done)).toBe(200);
      const run = await runIn(request, admin, made.runId);
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      expect(outputMember(run, 'result')).toEqual({ rows: 42 });
    } finally {
      await cleanup(request, made);
    }
  });

  test('a repeated completion is accepted once and a different one is refused', async ({ request, moduleFixture }) => {
    const made = await parked(request, moduleFixture, 'twice');
    try {
      const outcome = { status: 'SUCCEEDED', output: { rows: 1 } };
      expect((await completeTask(request, made.principal, made.task.id, outcome)).status).toBe(200);
      expect((await completeTask(request, made.principal, made.task.id, outcome)).status).toBe(200);
      const other = await completeTask(request, made.principal, made.task.id, { status: 'SUCCEEDED', output: { rows: 2 } });
      expectError(other, 409, 'MODULE_TASK_FINAL');
      expect(outputMember(await runIn(request, admin, made.runId), 'result')).toEqual({ rows: 1 });
    } finally {
      await cleanup(request, made);
    }
  });

  test('a heartbeat returns a token and never extends the task', async ({ request, moduleFixture }) => {
    const made = await parked(request, moduleFixture, 'beat');
    try {
      const beat = await heartbeat(request, made.principal, made.task.id);
      expect(beat.status, 'a heartbeat answers 201').toBe(201);
      expect(beat.headers['cache-control']).toContain('no-store');
      const attributes = resourceOf(beat).attributes;
      expect(Date.parse(String(attributes.taskExpiresAt))).toBe(Date.parse(made.task.expiresAt));
      expect(typeof attributes.accessToken).toBe('string');
      const renewed = principalClient(admin.base, String(attributes.accessToken));
      const done = await completeTask(request, renewed, made.task.id, { status: 'FAILED', error: { name: 'States.TaskFailed' } });
      // `States.` names are the engine's (spec C2): a module cannot raise one.
      expectError(done, 422, 'MODULE_TASK_OUTCOME_INVALID');
      expect((await completeTask(request, renewed, made.task.id, { status: 'SUCCEEDED', output: {} })).status).toBe(200);
      expectError(await heartbeat(request, renewed, made.task.id), 409, 'MODULE_TASK_FINAL');
    } finally {
      await cleanup(request, made);
    }
  });

  test("only the install's own principal completes a task", async ({ request, moduleFixture }) => {
    const made = await parked(request, moduleFixture, 'mine');
    const otherSpace = moduleFixture.space('other');
    const other = await installInvocation(request, admin, moduleFixture, { space: otherSpace });
    try {
      const outcome = { status: 'SUCCEEDED', output: { stolen: true } };
      expectError(await completeTask(request, admin, made.task.id, outcome), 403, 'FORBIDDEN');
      expectError(await completeTask(request, await principalFor(otherSpace), made.task.id, outcome), 404, 'NOT_FOUND');
      expect((await completeTask(request, made.principal, made.task.id, { status: 'SUCCEEDED', output: 'text' })).status).toBe(400);
      const waiting = await runIn(request, admin, made.runId, ['WAITING']);
      expect(waiting.attributes.status, 'a refused completion consumes nothing').toBe('WAITING');
    } finally {
      await uninstallModule(request, admin, other);
      await cleanup(request, made);
    }
  });

  test('a task nobody completes raises States.Timeout at its deadline', async ({ request, moduleFixture }) => {
    const made = await parked(request, moduleFixture, 'expire', 3);
    try {
      const run = await runIn(request, admin, made.runId);
      expect(errorNameOf(run)).toBe('States.Timeout');
      const late = await completeTask(request, made.principal, made.task.id, { status: 'SUCCEEDED', output: {} });
      expectError(late, 409, 'MODULE_TASK_FINAL');
    } finally {
      await cleanup(request, made);
    }
  });

  test('cancelling the run cancels its task', async ({ request, moduleFixture }) => {
    const made = await parked(request, moduleFixture, 'cancel');
    try {
      await runIn(request, admin, made.runId, ['WAITING']);
      expect((await cancelRun(request, admin, made.runId)).status).toBe(200);
      const late = await completeTask(request, made.principal, made.task.id, { status: 'SUCCEEDED', output: {} });
      expect(expectError(late, 409, 'MODULE_TASK_FINAL').meta).toMatchObject({ status: 'CANCELLED' });
    } finally {
      await cleanup(request, made);
    }
  });

  test('another tenant cannot read or complete a task', async ({ request, moduleFixture }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN');
    const made = await parked(request, moduleFixture, 'isolated');
    try {
      expect((await call(request, other, 'GET', `${TASKS}/${made.task.id}`)).status).toBe(404);
      const taken = await completeTask(request, other, made.task.id, { status: 'SUCCEEDED', output: {} });
      expect([403, 404], show(taken)).toContain(taken.status);
      const listed = await call(request, other, 'GET', `${TASKS}?filter[status][eq]=PENDING`);
      const ids = Array.isArray(listed.body.data) ? listed.body.data.map((row) => (isRecord(row) ? row.id : null)) : [];
      expect(ids).not.toContain(made.task.id);
    } finally {
      await cleanup(request, made);
    }
  });
});

test.describe('P4.04 jobs', forSlice('p4/04'), () => {
  async function withJob(request: APIRequestContext, fixture: ModuleFixture, key: string, more: Partial<ModuleSpec> = {}) {
    const space = fixture.space(key);
    const id = more.id ?? moduleId();
    const install = await installInvocation(request, admin, fixture, { space, id, jobs: [{ key }], ...more });
    return { install, space, jobType: qualified(id, key) };
  }

  test("a run of a module's job type calls the module's job", async ({ request, moduleFixture }) => {
    const { install, space, jobType } = await withJob(request, moduleFixture, 'nightly');
    let scheduleId: string | null = null;
    try {
      space.serve('jobs/nightly', output({ synced: 3 }));
      scheduleId = (await createSchedule(request, admin, jobType, { depth: 2 })).id;
      const run = await ranNow(request, admin, scheduleId);
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
      expect(run.attributes.output).toEqual({ synced: 3 });
      const calls = jobCallsOf(space, 'nightly');
      expect(calls).toHaveLength(1);
      const claims = await claimsOf(request, moduleFixture, space, calls[0]);
      expect(claims.caller, 'a job run names no caller').toBeUndefined();
      expect(calls[0].headers['idempotency-key']).toBe(storedId('jru', run.id));
      expect(bodyOf(calls[0])).toMatchObject({ runId: storedId('jru', run.id), job: 'nightly', parameters: { depth: 2 } });
    } finally {
      await deleteSchedule(request, admin, scheduleId);
      await uninstallModule(request, admin, install);
    }
  });

  test('a packaged schedule is created at install and removed at uninstall', async ({ request, moduleFixture }) => {
    const id = moduleId();
    const name = `s-${id}`;
    const { install } = await withJob(request, moduleFixture, 'sweep', {
      id,
      schedules: [{ name, jobType: qualified(id, 'sweep'), cron: '17 3 1 1 *' }],
    });
    let removed = false;
    try {
      const [schedule] = await schedulesNamed(request, admin, name);
      expect(schedule?.attributes).toMatchObject({ jobType: qualified(id, 'sweep'), active: true });
      await uninstallModule(request, admin, install);
      removed = true;
      expect(await schedulesNamed(request, admin, name)).toHaveLength(0);
    } finally {
      if (!removed) await uninstallModule(request, admin, install);
    }
  });

  test("a disabled install's job run is SKIPPED", async ({ request, moduleFixture }) => {
    const { install, space, jobType } = await withJob(request, moduleFixture, 'paused');
    let scheduleId: string | null = null;
    try {
      space.serve('jobs/paused', output({}));
      scheduleId = (await createSchedule(request, admin, jobType)).id;
      await setInstallEnabled(request, admin, install, false);
      const run = await ranNow(request, admin, scheduleId);
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SKIPPED');
      expect(JSON.stringify(run.attributes)).toContain('MODULE_NOT_ACTIVE');
      expect(jobCallsOf(space, 'paused')).toHaveLength(0);
    } finally {
      await deleteSchedule(request, admin, scheduleId);
      await uninstallModule(request, admin, install);
    }
  });

  test("a job's 4xx fails the run HANDLER_FAILED", async ({ request, moduleFixture }) => {
    const id = moduleId();
    const { install, space, jobType } = await withJob(request, moduleFixture, 'refuse', {
      id,
      jobTypes: [jobTypeRow(id, 'refuse', { retry: { maxAttempts: 3, backoffSeconds: 1 } })],
    });
    let scheduleId: string | null = null;
    try {
      space.serve('jobs/refuse', answer({ errors: [{ code: 'NOT_CONFIGURED', detail: 'no region' }] }, 422));
      scheduleId = (await createSchedule(request, admin, jobType)).id;
      const run = await ranNow(request, admin, scheduleId);
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('FAILED');
      expect(JSON.stringify(run.attributes)).toContain('HANDLER_FAILED');
      expect(jobCallsOf(space, 'refuse'), 'a 4xx is not retried').toHaveLength(1);
    } finally {
      await deleteSchedule(request, admin, scheduleId);
      await uninstallModule(request, admin, install);
    }
  });
});

test.describe('P4.04 settings and credentials', forSlice('p4/04'), () => {
  test("a setting's default, the tenant's value and its validation", async ({ request, moduleFixture }) => {
    const { install, space, tool } = await withAction(request, moduleFixture, 'configured', {
      settings: [
        { key: 'region', displayName: 'Region', schema: { type: 'string', enum: ['eu', 'us'] }, default: 'eu' },
        { key: 'batch.size', displayName: 'Batch size', schema: { type: 'integer', minimum: 1, maximum: 500 }, default: 50 },
      ],
    });
    try {
      space.serve('actions/configured', output({}));
      const pointer = '/data/attributes/settings';
      expect((await patchSettings(request, admin, install.installId, { region: 'mars' })).status).toBe(400);
      expectError(await patchSettings(request, admin, install.installId, { nope: 1 }), 400, 'unknownKey', `${pointer}/nope`);
      const saved = await patchSettings(request, admin, install.installId, { region: 'us' });
      expect(saved.status, show(saved)).toBe(200);
      expect(resourceOf(saved).attributes).toMatchObject({ settings: { region: 'us' }, resolvedSettings: { region: 'us', 'batch.size': 50 } });
      await runTask(request, admin, tool);
      expect(bodyOf(actionCallsOf(space, 'configured')[0]).settings).toEqual({ region: 'us', 'batch.size': 50 });
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a module reads only the credentials it declared', async ({ request, moduleFixture }) => {
    const declaredName = credentialName();
    const undeclaredName = credentialName();
    const declared = await githubCredential(request, declaredName);
    const undeclared = await githubCredential(request, undeclaredName);
    const space = moduleFixture.space('reader');
    const install = await installInvocation(request, admin, moduleFixture, {
      space,
      credentials: [{ key: declaredName, type: 'github-token' }],
      egress: ['api.github.com:443'],
    });
    try {
      const principal = await principalFor(space);
      const read = await readCredential(request, principal, declaredName, 'ACC:read');
      expect(read.status, 'the declared credential is read').toBe(201);
      expect(read.headers['cache-control']).toContain('no-store');
      const attributes = resourceOf(read).attributes;
      expect(attributes.credentialType).toBe('github-token');
      expect(isRecord(attributes.secret) && attributes.secret.token === declared.token, 'the secret is the stored one').toBe(true);

      const refused = await readCredential(request, principal, undeclaredName);
      expectError(refused, 403, 'CREDENTIAL_NOT_DECLARED');
      expect(JSON.stringify(refused.body).includes(undeclared.token), 'a refusal holds no secret').toBe(false);
      expectError(await readCredential(request, admin, declaredName), 403, 'FORBIDDEN');

      await setInstallEnabled(request, admin, install, false);
      expect([401, 403]).toContain((await readCredential(request, principal, declaredName)).status);
    } finally {
      await uninstallModule(request, admin, install);
      await call(request, admin, 'DELETE', `/api/credentials/${declared.id}`);
      await call(request, admin, 'DELETE', `/api/credentials/${undeclared.id}`);
    }
  });

  test('a credential bound to a host outside the consent is refused', async ({ request, moduleFixture }) => {
    const name = credentialName();
    const credential = await githubCredential(request, name);
    const space = moduleFixture.space('unbound');
    // No `egress`: the consent lists the base URL's host only, not api.github.com.
    const install = await installInvocation(request, admin, moduleFixture, { space, credentials: [{ key: name, type: 'github-token' }] });
    try {
      const refused = await readCredential(request, await principalFor(space), name);
      expectError(refused, 422, 'CREDENTIAL_BINDING_MISMATCH');
      expect(JSON.stringify(refused.body).includes(credential.token)).toBe(false);
    } finally {
      await uninstallModule(request, admin, install);
      await call(request, admin, 'DELETE', `/api/credentials/${credential.id}`);
    }
  });
});

test.describe('P4.04 health', forSlice('p4/04'), () => {
  test('repeated failures degrade the install, and a healthy probe recovers it', async ({ request, moduleFixture }) => {
    const { install, space, tool } = await withAction(request, moduleFixture, 'down');
    try {
      space.serve('actions/down', { status: 503 });
      space.serve('health', { status: 503 });
      // `modules.breaker.failure-threshold` defaults to 5 (spec C33).
      for (let failure = 0; failure < 5; failure += 1) {
        expect(errorNameOf(await runTask(request, admin, tool))).toBe('Module.Unavailable');
      }
      const degraded = await awaitHealth(request, admin, install.installId, 'degraded');
      expect(degraded.consecutiveFailures).toBeGreaterThanOrEqual(5);
      expect(degraded.retryAt).toEqual(expect.any(String));

      const before = actionCallsOf(space, 'down').length;
      expect(errorNameOf(await runTask(request, admin, tool))).toBe('Module.Unavailable');
      expect(actionCallsOf(space, 'down'), 'an open breaker calls nothing').toHaveLength(before);

      space.serve('actions/down', output({ back: true }));
      space.serve('health', HEALTHY);
      await awaitHealth(request, admin, install.installId, 'ok');
      const run = await runTask(request, admin, tool);
      expect(run.attributes.status, JSON.stringify(run.attributes)).toBe('SUCCEEDED');
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test("a module's 4xx never opens the breaker", async ({ request, moduleFixture }) => {
    const { install, space, tool } = await withAction(request, moduleFixture, 'picky');
    try {
      space.serve('actions/picky', answer({ errors: [{ code: 'BAD_INPUT' }] }, 400));
      for (let refusal = 0; refusal < 6; refusal += 1) {
        expect(errorNameOf(await runTask(request, admin, tool))).toBe('States.TaskFailed');
      }
      expect(actionCallsOf(space, 'picky')).toHaveLength(6);
      const health = await awaitHealth(request, admin, install.installId, 'ok');
      expect(health.consecutiveFailures).toBe(0);
    } finally {
      await uninstallModule(request, admin, install);
    }
  });

  test('a health check on demand carries no token and reports the answer', async ({ request, moduleFixture }) => {
    const { install, space } = await withAction(request, moduleFixture, 'probe');
    try {
      space.serve('health', HEALTHY);
      const healthy = await checkHealth(request, admin, install.installId);
      expect(healthy.status, show(healthy)).toBe(201);
      expect(resourceOf(healthy).attributes).toMatchObject({ healthy: true, status: 200, health: { state: 'ok' } });
      const [probe] = healthCallsOf(space);
      await claimsOf(request, moduleFixture, space, probe);
      expect(principalTokenOf(probe), 'a health probe carries no Kn-Access-Token').toBeNull();

      space.serve('health', answer({ status: 'degraded' }));
      const unhealthy = await checkHealth(request, admin, install.installId);
      expect(resourceOf(unhealthy).attributes).toMatchObject({ healthy: false, status: 200 });

      await setInstallEnabled(request, admin, install, false);
      expectError(await checkHealth(request, admin, install.installId), 409, 'MODULE_NOT_ACTIVE');
    } finally {
      await uninstallModule(request, admin, install);
    }
  });
});
