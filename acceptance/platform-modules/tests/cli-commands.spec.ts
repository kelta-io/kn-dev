/**
 * P5.21 — kn-cli records, flow runs and admin commands (spec
 * kn-dev/specs/p5/21-cli-records-flows-admin.md §6, black-box). Kelta Next only. Every case needs
 * slice p5/21 and skips until it is built.
 *
 * The cases run the binary the stack serves for this runner (support/cli.ts `cliBinary`), each in
 * its own config directory with the file store. A case that needs a session signs tenant A's admin
 * in through the browser (`login`); the others connect with KN_BASE_URL and KN_API_TOKEN. Fixtures
 * (a collection, a flow, users) are made through the API with API_TOKEN, with unique names, and
 * removed at the end. Environment: support/api.ts and support/cli.ts; the platform case also reads
 * PLATFORM_BASE_URL and PLATFORM_TOKEN (support/observability.ts documents them).
 */
import { storedId, withCollectionPrefix } from '../../support/wire';
import { grantOwnedRecordAccess, releaseOwnedRecordAccess, type RecordAccess } from '../../support/owned-record-access';
import { existsSync, mkdtempSync, readFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import path from 'node:path';

import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, member, optional, resourceOf, resourcesOf, show, tenantB, uniqueName, until } from '../support/api';
import { configDir, env, eventually, firstError, login, mintPat, modeOf, run, type Run } from '../support/cli';
import { registerSecret } from '../support/run-secrets';
import { forSlice, sliceBuilt } from '../support/slices';

/** KN_BASE_URL + KN_API_TOKEN for tenant A's admin: a connection with no profile on disk. */
function asAdmin(): Record<string, string> {
  return { KN_BASE_URL: env.baseUrl, KN_API_TOKEN: registerSecret(admin.token ?? '') };
}

/** Runs `args` as tenant A's admin through the environment connection. */
function cli(args: string[], extra: { stdin?: string } = {}): Promise<Run> {
  return run(args, { dir: configDir(), env: asAdmin(), ...extra });
}

/** Stdout of a successful run, parsed. */
function json<T>(result: Run): T {
  expect(result.status, result.stderr).toBe(0);
  return JSON.parse(result.stdout) as T;
}

interface Doc {
  data: { id: string; type: string; attributes: Record<string, unknown> } | Array<{ id: string; type: string; attributes: Record<string, unknown> }>;
  links?: Record<string, unknown>;
  meta?: Record<string, unknown>;
}

function rows(doc: Doc): Array<{ id: string; type: string; attributes: Record<string, unknown> }> {
  return Array.isArray(doc.data) ? doc.data : [doc.data];
}

function one(doc: Doc): { id: string; type: string; attributes: Record<string, unknown> } {
  expect(Array.isArray(doc.data)).toBe(false);
  return doc.data as { id: string; type: string; attributes: Record<string, unknown> };
}

// ---------------------------------------------------------------------------------------------
// Fixtures through the API (spec p1/07, p1/08, p3/02).
// ---------------------------------------------------------------------------------------------

interface Collection {
  id: string;
  name: string;
  recordAccessGrant?: string;
}

async function settleFixture(description: string, check: () => Promise<boolean>): Promise<void> {
  if (!await until(check, (ok) => ok, 30_000)) throw new Error(`timed out: ${description}`);
}

/** A user collection with `title` (STRING), `amount` (INTEGER) and `done` (BOOLEAN). */
async function createCollection(request: APIRequestContext, access: RecordAccess): Promise<Collection> {
  const name = uniqueName('acc_cli');
  const made = await withCollectionPrefix(name, (idPrefix) => call(request, admin, 'POST', '/api/collections', { data: { type: 'collections', attributes: { name, displayName: `CLI ${name}`, idPrefix } } }));
  expect(made.status, show(made)).toBe(201);
  const id = resourceOf(made).id;
  const recordAccessGrant = await grantOwnedRecordAccess(
    (method, path, body) => call(request, admin, method, path, body), settleFixture,
    sliceBuilt('p2/14'), { id, name }, access,
  );
  for (const [field, fieldType] of [['title', 'STRING'], ['amount', 'INTEGER'], ['done', 'BOOLEAN']] as const) {
    const added = await call(request, admin, 'POST', '/api/fields', {
      // A reference is a relationship (spec p2/40 rule 4).
      // `title` is searchable: search indexes only searchable fields and the display field (spec
      // p2/32 R5), and `records search` finds the record by it.
      data: { type: 'fields', attributes: { name: field, displayName: field, fieldType, ...(field === 'title' ? { searchable: true } : {}) }, relationships: { collectionId: { data: { type: 'collections', id } } } },
    });
    expect(added.status, show(added)).toBe(201);
  }
  const served = await until(() => call(request, admin, 'GET', `/api/${name}?page[size]=1`), (result) => result.status === 200, 30_000);
  expect(served.status, show(served)).toBe(200);
  return { id, name, recordAccessGrant };
}

async function deleteCollection(request: APIRequestContext, collection: Collection): Promise<void> {
  try {
    if (collection.recordAccessGrant !== undefined) await releaseOwnedRecordAccess(
      (method, path, body) => call(request, admin, method, path, body), settleFixture, collection.recordAccessGrant,
    );
  } finally {
    await call(request, admin, 'DELETE', `/api/collections/${collection.id}?confirmDestructive=true`);
  }
}

/** A manual flow with `definition`, active; returns its name and id. */
async function createFlow(request: APIRequestContext, definition: Record<string, unknown>, extra: Record<string, unknown> = {}): Promise<{ id: string; name: string }> {
  const name = uniqueName('acc-cli-flow').replace(/_/g, '-');
  const made = await call(request, admin, 'POST', '/api/flows', {
    data: { type: 'flows', attributes: { name, displayName: 'CLI flow', active: true, trigger: { type: 'manual', config: {} }, definition, ...extra } },
  });
  expect(made.status, show(made)).toBe(201);
  return { id: resourceOf(made).id, name };
}

async function deleteFlow(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, 'DELETE', `/api/flows/${id}`);
}

/** A new ACTIVE INTERNAL user of tenant A without a credential. */
async function createUser(request: APIRequestContext): Promise<{ id: string; email: string }> {
  const email = `${uniqueName('cli').replace(/_/g, '-')}@example.com`;
  const made = await call(request, admin, 'POST', '/api/users', { data: { type: 'users', attributes: { email, firstName: 'CLI', lastName: 'Acceptance' } } });
  expect(made.status, show(made)).toBe(201);
  return { id: resourceOf(made).id, email };
}

async function deactivateUser(request: APIRequestContext, id: string): Promise<void> {
  await call(request, admin, 'PATCH', `/api/users/${id}`, { data: { type: 'users', id, attributes: { status: 'INACTIVE' } } });
}

const SUCCEED = { startAt: 'Done', states: { Done: { type: 'pass', result: { ok: 'passed' }, resultPath: '$.result', end: true } } };
const BOOM = { startAt: 'Boom', states: { Boom: { type: 'fail', error: 'Acc.Boom', cause: 'it failed on purpose' } } };
const LONG_WAIT = { startAt: 'Wait', states: { Wait: { type: 'wait', seconds: 3600, next: 'Done' }, Done: { type: 'succeed' } } };

// ---------------------------------------------------------------------------------------------
// Records (C5–C13).
// ---------------------------------------------------------------------------------------------

test.describe('P5.21 kn-cli: records', forSlice('p5/21'), () => {
  test('records round trip: create with typed --set values, get, list with a filter, update and delete', async ({ request }) => {
    const collection = await createCollection(request, { canRead: true, canCreate: true, canEdit: true, canDelete: true });
    try {
      const created = one(json<Doc>(await cli(['records', 'create', collection.name, '--set', 'title=Acme', '--set', 'amount=42', '--set', 'done=false', '--output', 'json'])));
      // C9: the values are typed by the definition, not sent as strings
      expect(created.attributes.amount).toBe(42);
      expect(created.attributes.done).toBe(false);

      const got = one(json<Doc>(await cli(['records', 'get', collection.name, created.id, '--output', 'json'])));
      expect(got.attributes.title).toBe('Acme');

      const listed = rows(json<Doc>(await cli(['records', 'list', collection.name, '--filter', 'amount.gte=40', '--output', 'json'])));
      expect(listed.map((row) => row.id)).toContain(created.id);
      const none = rows(json<Doc>(await cli(['records', 'list', collection.name, '--filter', 'amount.gt=42', '--output', 'json'])));
      expect(none.map((row) => row.id)).not.toContain(created.id);

      const updated = one(json<Doc>(await cli(['records', 'update', collection.name, created.id, '--set', 'done=true', '--output', 'json'])));
      expect(updated.attributes.done).toBe(true);
      expect(updated.attributes.title).toBe('Acme');

      const text = await cli(['records', 'list', collection.name, '--output', 'text']);
      expect(text.status, text.stderr).toBe(0);
      expect(text.stdout).toContain(created.id);

      expect((await cli(['records', 'delete', collection.name, created.id, '--yes'])).status).toBe(0);
      const gone = await cli(['records', 'get', collection.name, created.id, '--output', 'json']);
      expect(gone.status).toBe(4);
    } finally {
      await deleteCollection(request, collection);
    }
  });

  test('an unknown field is refused with exit 2 and nothing is written', async ({ request }) => {
    const collection = await createCollection(request, { canRead: true, canCreate: true });
    try {
      const result = await cli(['records', 'create', collection.name, '--set', 'titel=Acme', '--output', 'json']);
      expect(result.status).toBe(2);
      expect(firstError(result).code).toBe('UNKNOWN_FIELD');
      const bad = await cli(['records', 'create', collection.name, '--set', 'amount=many', '--output', 'json']);
      expect(bad.status).toBe(2);
      expect(firstError(bad).code).toBe('INVALID_VALUE');
      const listed = await call(request, admin, 'GET', `/api/${collection.name}`);
      expect(resourcesOf(listed)).toHaveLength(0);
    } finally {
      await deleteCollection(request, collection);
    }
  });

  test('an unknown collection exits 4', async () => {
    const result = await cli(['records', 'list', uniqueName('acc_missing'), '--output', 'json']);
    expect(result.status).toBe(4);
    expect(result.stdout).toBe('');
  });

  test('--all follows links.next across pages and --max stops with a warning', async ({ request }) => {
    const collection = await createCollection(request, { canRead: true, canCreate: true });
    try {
      for (let i = 0; i < 5; i += 1) {
        const made = await call(request, admin, 'POST', `/api/${collection.name}`, { data: { type: collection.name, attributes: { title: `row ${i}`, amount: i } } });
        expect(made.status, show(made)).toBe(201);
      }
      const page = json<Doc>(await cli(['records', 'list', collection.name, '--size', '2', '--output', 'json']));
      expect(rows(page)).toHaveLength(2);
      expect(page.links?.next).toBeTruthy();

      const all = json<Doc>(await cli(['records', 'list', collection.name, '--size', '2', '--all', '--output', 'json']));
      expect(new Set(rows(all).map((row) => row.id)).size).toBe(5);
      expect(all.meta?.truncated).toBe(false);

      const capped = await cli(['records', 'list', collection.name, '--size', '2', '--all', '--max', '3', '--output', 'json']);
      const document = json<Doc>(capped);
      expect(rows(document)).toHaveLength(3);
      expect(document.meta?.truncated).toBe(true);
      expect(capped.stderr).toContain('3');
    } finally {
      await deleteCollection(request, collection);
    }
  });

  test('records delete without --yes and no terminal exits 2 and the record stays', async ({ request }) => {
    const collection = await createCollection(request, { canRead: true, canCreate: true, canDelete: true });
    try {
      const made = await call(request, admin, 'POST', `/api/${collection.name}`, { data: { type: collection.name, attributes: { title: 'keep' } } });
      expect(made.status, show(made)).toBe(201);
      const id = resourceOf(made).id;
      const result = await cli(['records', 'delete', collection.name, id, '--output', 'json']);
      expect(result.status).toBe(2);
      expect(firstError(result).code).toBe('CONFIRMATION_REQUIRED');
      expect((await call(request, admin, 'GET', `/api/${collection.name}/${id}`)).status).toBe(200);
    } finally {
      await deleteCollection(request, collection);
    }
  });

  test('records search finds a record by its display value', async ({ request }) => {
    const collection = await createCollection(request, { canRead: true, canCreate: true });
    try {
      const word = `zq${Date.now().toString(36)}`;
      const made = await call(request, admin, 'POST', `/api/${collection.name}`, { data: { type: collection.name, attributes: { title: `${word} search` } } });
      expect(made.status, show(made)).toBe(201);
      const id = resourceOf(made).id;
      let found = false;
      const ends = Date.now() + 60_000;
      while (!found && Date.now() < ends) {
        const result = await cli(['records', 'search', word, '--output', 'json']);
        expect(result.status, result.stderr).toBe(0);
        found = JSON.stringify(JSON.parse(result.stdout)).includes(id);
        if (!found) await new Promise((resolve) => setTimeout(resolve, 1000));
      }
      expect(found, 'the record is found within 60 s').toBe(true);
    } finally {
      await deleteCollection(request, collection);
    }
  });
});

// ---------------------------------------------------------------------------------------------
// Flow runs (C15–C19).
// ---------------------------------------------------------------------------------------------

test.describe('P5.21 kn-cli: flow runs', forSlice('p5/21'), () => {
  test('flow-runs start --wait prints the output of a succeeded run', async ({ request }) => {
    const flow = await createFlow(request, SUCCEED, {
      inputSchema: { type: 'object', properties: { message: { type: 'string' } }, additionalProperties: false },
    });
    try {
      const result = await cli(['flow-runs', 'start', flow.name, '--set', 'message=hello', '--wait', '--timeout', '120', '--output', 'json']);
      const runDoc = one(json<Doc>(result));
      expect(runDoc.attributes.status).toBe('SUCCEEDED');
      expect(JSON.stringify(runDoc.attributes.output)).toContain('passed');
      // C16: a key the input schema lacks is refused before any request
      const unknown = await cli(['flow-runs', 'start', flow.name, '--set', 'other=1', '--output', 'json']);
      expect(unknown.status).toBe(2);
      expect(firstError(unknown).code).toBe('UNKNOWN_FIELD');
    } finally {
      await deleteFlow(request, flow.id);
    }
  });

  test('flow-runs start --wait of a failing flow exits 1 FLOW_RUN_FAILED with the run id', async ({ request }) => {
    const flow = await createFlow(request, BOOM);
    try {
      const result = await cli(['flow-runs', 'start', flow.name, '--wait', '--timeout', '120', '--output', 'json']);
      expect(result.status).toBe(1);
      const error = firstError(result);
      expect(error.code).toBe('FLOW_RUN_FAILED');
      const runId = String(error.meta?.runId ?? '');
      expect(runId).not.toBe('');
      const stored = await call(request, admin, 'GET', `/api/flow-runs/${runId}`);
      expect(resourceOf(stored).attributes.status).toBe('FAILED');
    } finally {
      await deleteFlow(request, flow.id);
    }
  });

  test('a waiting run is listed, read with its steps, cancelled, and retried', async ({ request }) => {
    const flow = await createFlow(request, LONG_WAIT);
    try {
      const started = one(json<Doc>(await cli(['flow-runs', 'start', flow.name, '--output', 'json'])));
      await eventually('the run waits', async () => {
        const read = await call(request, admin, 'GET', `/api/flow-runs/${started.id}`);
        return resourceOf(read).attributes.status === 'WAITING';
      });
      const listed = rows(json<Doc>(await cli(['flow-runs', 'list', '--flow', flow.name, '--status', 'WAITING', '--output', 'json'])));
      expect(listed.map((row) => row.id)).toContain(started.id);

      const detail = await cli(['flow-runs', 'get', started.id, '--steps', '--output', 'text']);
      expect(detail.status, detail.stderr).toBe(0);
      expect(detail.stdout).toContain('Wait');

      const refused = await cli(['flow-runs', 'cancel', started.id, '--output', 'json']);
      expect(refused.status).toBe(2);
      const cancelled = one(json<Doc>(await cli(['flow-runs', 'cancel', started.id, '--yes', '--output', 'json'])));
      expect(cancelled.attributes.status).toBe('CANCELLED');
      const again = await cli(['flow-runs', 'cancel', started.id, '--yes', '--output', 'json']);
      expect(again.status).toBe(5);

      const retried = one(json<Doc>(await cli(['flow-runs', 'retry', started.id, '--output', 'json'])));
      expect(retried.id).not.toBe(started.id);
      await cli(['flow-runs', 'cancel', retried.id, '--yes']);
    } finally {
      await deleteFlow(request, flow.id);
    }
  });
});

// ---------------------------------------------------------------------------------------------
// Tokens and users (C4, C20–C28).
// ---------------------------------------------------------------------------------------------

test.describe('P5.21 kn-cli: tokens and users', forSlice('p5/21'), () => {
  test('tokens create prints the token once, list shows it without the token, revoke ends it', async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const name = uniqueName('cli token');
    const created = await run(['tokens', 'create', '--name', name, '--expires-in', '2', '--output', 'text'], { dir });
    expect(created.status, created.stderr).toBe(0);
    const token = registerSecret(created.stdout.trim());
    expect(token.startsWith('klt_')).toBe(true);
    expect(created.stderr).not.toContain(token);

    const listed = await run(['tokens', 'list', '--output', 'json'], { dir });
    const row = rows(json<Doc>(listed)).find((entry) => entry.attributes.name === name);
    expect(row).toBeDefined();
    expect(listed.stdout).not.toContain(token);
    expect(readFileSync(path.join(dir, 'config.json'), 'utf-8')).not.toContain(token);

    const ok = await fetch(`${env.baseUrl}/api/me`, { headers: { Authorization: `Bearer ${token}`, Accept: 'application/vnd.api+json' } });
    expect(ok.status).toBe(200);
    expect((await run(['tokens', 'revoke', row?.id ?? '', '--yes'], { dir })).status).toBe(0);
    await eventually('the revoked token is refused', async () => {
      const answer = await fetch(`${env.baseUrl}/api/me`, { headers: { Authorization: `Bearer ${token}`, Accept: 'application/vnd.api+json' } });
      return answer.status === 401;
    });
  });

  test('tokens create on a PAT connection exits 3 SESSION_REQUIRED and mints nothing', async ({ browser }) => {
    const session = configDir();
    await login(browser, session);
    const pat = await mintPat(session);
    try {
      const name = uniqueName('cli refused');
      const result = await run(['tokens', 'create', '--name', name, '--output', 'json'], { dir: configDir(), env: { KN_BASE_URL: env.baseUrl, KN_API_TOKEN: pat.token } });
      expect(result.status).toBe(3);
      expect(firstError(result).code).toBe('SESSION_REQUIRED');
      const listed = rows(json<Doc>(await run(['tokens', 'list', '--output', 'json'], { dir: session })));
      expect(listed.some((entry) => entry.attributes.name === name)).toBe(false);
    } finally {
      await run(['tokens', 'revoke', pat.id, '--yes'], { dir: session });
    }
  });

  test('users invite queues an invitation for a new user', async ({ browser, request }) => {
    const user = await createUser(request);
    try {
      const dir = configDir();
      await login(browser, dir);
      const result = await run(['users', 'invite', user.email.toUpperCase(), '--output', 'json'], { dir });
      const answer = one(json<Doc>(result));
      expect(answer.type).toBe('user-invitations');
      expect(answer.attributes.state).toBe('PENDING');
    } finally {
      await deactivateUser(request, user.id);
    }
  });

  test('users claim-link --out writes the link to a new 0600 file', async ({ browser, request }) => {
    const user = await createUser(request);
    try {
      const dir = configDir();
      await login(browser, dir);
      const out = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-claim-')), 'link');
      const result = await run(['users', 'claim-link', user.id, '--out', out, '--yes'], { dir });
      expect(result.status, result.stderr).toBe(0);
      expect(existsSync(out)).toBe(true);
      expect(modeOf(out)).toBe(0o600);
      const link = registerSecret(readFileSync(out, 'utf-8').trim());
      expect(link.startsWith('http')).toBe(true);
      expect(result.stdout).not.toContain(link);
      expect(result.stderr).not.toContain(link);
      const twice = await run(['users', 'claim-link', user.id, '--out', out, '--yes', '--output', 'json'], { dir });
      expect(twice.status).toBe(5);
      expect(firstError(twice).code).toBe('FILE_EXISTS');
    } finally {
      await deactivateUser(request, user.id);
    }
  });

  test("users sign-ins lists the admin's own sign-in", async ({ browser }) => {
    const dir = configDir();
    await login(browser, dir);
    const result = await run(['users', 'sign-ins', env.username, '--output', 'json'], { dir });
    const events = rows(json<Doc>(result));
    expect(events.length).toBeGreaterThan(0);
    expect(events.every((event) => event.attributes.category === 'sign-in')).toBe(true);
  });
});

// ---------------------------------------------------------------------------------------------
// Quotas and audit (C29, C32).
// ---------------------------------------------------------------------------------------------

test.describe('P5.21 kn-cli: quotas and audit', forSlice('p5/21'), () => {
  test('quotas list shows each quota with its limit, source and usage', async () => {
    const listed = rows(json<Doc>(await cli(['quotas', 'list', '--output', 'json'])));
    expect(listed.length).toBeGreaterThan(0);
    for (const quota of listed) {
      expect(String(quota.attributes.key)).toMatch(/quota/);
      expect(quota.attributes.source).toBeDefined();
    }
    const text = await cli(['quotas', 'list', '--output', 'text']);
    expect(text.status, text.stderr).toBe(0);
    expect(text.stdout).toContain('quota.');
  });

  test('audit events --category sign-in and audit config list newest first', async () => {
    const events = rows(json<Doc>(await cli(['audit', 'events', '--category', 'sign-in', '--size', '20', '--output', 'json'])));
    expect(events.every((event) => event.attributes.category === 'sign-in')).toBe(true);
    const times = events.map((event) => String(event.attributes.occurredAt));
    expect([...times].sort().reverse()).toEqual(times);
    const config = await cli(['audit', 'config', '--size', '5', '--output', 'json']);
    expect(config.status, config.stderr).toBe(0);
    const bad = await cli(['audit', 'events', '--since', 'yesterday', '--output', 'json']);
    expect(bad.status).toBe(2);
  });
});

// ---------------------------------------------------------------------------------------------
// Negative paths every command shares (C34).
// ---------------------------------------------------------------------------------------------

test.describe('P5.21 kn-cli: refusals', forSlice('p5/21'), () => {
  test("a tenant admin running tenants list exits 1 with the server's 403", async () => {
    const result = await cli(['tenants', 'list', '--output', 'json']);
    expect(result.status).toBe(1);
    const error = firstError(result);
    expect(error.status).toBe('403');
    expect(error.detail).toBe('Platform admin required');
  });

  test("a member running audit events exits 1 with the server's 403", async () => {
    test.skip(member === null, 'MEMBER_TOKEN is not set');
    const result = await run(['audit', 'events', '--output', 'json'], {
      dir: configDir(),
      env: { KN_BASE_URL: env.baseUrl, KN_API_TOKEN: registerSecret(member?.token ?? '') },
    });
    expect(result.status).toBe(1);
    expect(firstError(result).status).toBe('403');
  });

  test("tenant A's token against tenant B's base URL exits 3", async () => {
    test.skip(tenantB === null, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const result = await run(['records', 'list', 'users', '--output', 'json'], {
      dir: configDir(),
      env: { KN_BASE_URL: tenantB?.base ?? '', KN_API_TOKEN: registerSecret(admin.token ?? '') },
    });
    expect(result.status).toBe(3);
    expect(result.stdout).toBe('');
  });

  test('a revoked token exits 3', async ({ browser }) => {
    const session = configDir();
    await login(browser, session);
    const pat = await mintPat(session);
    expect((await run(['tokens', 'revoke', pat.id, '--yes'], { dir: session })).status).toBe(0);
    await eventually('the revoked PAT is refused', async () => {
      const result = await run(['records', 'list', 'users', '--output', 'json'], { dir: configDir(), env: { KN_BASE_URL: env.baseUrl, KN_API_TOKEN: pat.token } });
      return result.status === 3;
    });
  });
});

// ---------------------------------------------------------------------------------------------
// Platform commands (C24, C30, C31, C32).
// ---------------------------------------------------------------------------------------------

test.describe('P5.21 kn-cli: platform commands', forSlice('p5/21'), () => {
  test('a platform admin creates a tenant with a claim link, sets its tier and a quota, clears it, and reads the platform audit', async ({ request }) => {
    const platformBase = optional('PLATFORM_BASE_URL');
    const platformToken = optional('PLATFORM_TOKEN');
    test.skip(platformBase === null || platformToken === null, 'PLATFORM_BASE_URL and PLATFORM_TOKEN are not set');
    const connection = { KN_BASE_URL: (platformBase ?? '').replace(/\/+$/, ''), KN_API_TOKEN: registerSecret(platformToken ?? '') };
    const as = (args: string[]): Promise<Run> => run(args, { dir: configDir(), env: connection });

    const slug = uniqueName('cli').replace(/_/g, '-');
    const out = path.join(mkdtempSync(path.join(tmpdir(), 'kn-cli-tenant-')), 'link');
    const created = await as([
      'tenants', 'create', '--slug', slug, '--name', `CLI ${slug}`, '--admin-email', `admin@${slug}.example.com`, '--claim-link-out', out, '--output', 'json',
    ]);
    const tenant = one(json<Doc>(created));
    try {
      expect(modeOf(out)).toBe(0o600);
      registerSecret(readFileSync(out, 'utf-8').trim());

      const got = one(json<Doc>(await as(['tenants', 'get', slug, '--output', 'json'])));
      expect(got.id).toBe(tenant.id);

      const tiers = await call(request, { label: 'platform admin', base: connection.KN_BASE_URL, token: connection.KN_API_TOKEN }, 'GET', '/api/admin/tiers');
      expect(tiers.status, show(tiers)).toBe(200);
      const tier = resourcesOf(tiers)[0]?.id ?? null;
      if (tier !== null) {
        const updated = one(json<Doc>(await as(['tenants', 'update', slug, '--tier', tier, '--output', 'json'])));
        expect(updated.attributes.edition).toBe(tier);
      }

      const quotas = rows(json<Doc>(await as(['quotas', 'list', '--tenant', slug, '--output', 'json'])));
      const key = String(quotas[0]?.attributes.key ?? '');
      expect(key).not.toBe('');
      expect((await as(['quotas', 'set', key, '7', '--tenant', slug, '--yes'])).status).toBe(0);
      const after = rows(json<Doc>(await as(['quotas', 'list', '--tenant', slug, '--output', 'json']))).find((row) => row.attributes.key === key);
      expect(after?.attributes.value).toBe(7);
      const notQuota = await as(['quotas', 'set', 'query.page-size.default', '7', '--tenant', slug, '--yes', '--output', 'json']);
      expect(notQuota.status).toBe(2);
      expect(firstError(notQuota).code).toBe('NOT_A_QUOTA');
      expect((await as(['quotas', 'clear', key, '--tenant', slug, '--yes'])).status).toBe(0);

      // The audit row is written after the create answers (the audit queue's relay): read until
      // it is there. `tenant.created` is a platform event about the tenant (target `tenant`), not an
      // action inside it, so `--tenant` (filter[targetTenantId]) never lists it: filter by type.
      await expect
        .poll(async () => rows(json<Doc>(await as(['audit', 'platform', '--type', 'tenant.created', '--output', 'json'])))
          .some((event) => event.attributes.targetId === storedId('tnt', tenant.id)), { timeout: 30_000, intervals: [1_000] })
        .toBe(true);
    } finally {
      await as(['tenants', 'update', slug, '--status', 'DECOMMISSIONED', '--yes']);
    }
  });
});
