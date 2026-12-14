/**
 * P6.10 — API calls from flows: approved hosts, `apis`, the derived api tools and their calls
 * (spec: kn-dev/specs/p6/10-api-operations.md, §6).
 *
 * Kelta Next only. Black-box through `/api/egress-hosts`, `/api/apis`, `/api/flow-tools`,
 * `/api/credentials`, `/api/flows` and `/api/flow-runs`, against the echo API of the test stacks'
 * GitHub stand-in (spec C20): no case reaches the internet.
 * Status (2026-11-19): drafts written with the spec; slice p6/10 is not built, so
 * `forSlice('p6/10')` skips them until a stack lists it.
 * Environment: support/api.ts and support/apis.ts.
 *
 * The cases share tenant A's approval of the echo host, which the first case that needs it makes
 * and no case removes (the removal case approves and removes a host of its own).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  expectError,
  isRecord,
  member,
  need,
  resourceOf,
  resourcesOf,
  show,
  tenantB,
  type ApiResult,
  type Resource,
} from '../support/api';
import {
  API_ERRORS,
  API_KEY,
  BASIC_AUTH,
  BEARER_TOKEN,
  ECHO_BASE,
  ECHO_HOST,
  PRIVATE_HOST,
  adminPat,
  approveEchoHost,
  callDefinition,
  createApi,
  deleteApi,
  deleteEgressHost,
  echoGet,
  echoPost,
  hasStandIn,
  mapDefinition,
  postApi,
  postEgressHost,
  sentWith,
  tag,
  toolKey,
  toolRow,
} from '../support/apis';
import { createFlow, deleteFlow, errorNameOf, finishedRun, launched, outputOf, postFlow, runSteps } from '../support/flows';
import { forSlice } from '../support/slices';
import { canary, createCredential, deleteCredential, expectNoLeak, postCredential, rawOf } from '../support/vault';

const STAND_IN = 'API_STAND_IN_URL (the echo API stand-in, spec p6/10 C20)';

interface Made {
  apis: string[];
  flows: string[];
  credentials: string[];
  hosts: string[];
}

/** Runs `definition` once as a launched flow with `input`; returns the final run and its steps. */
async function runOnce(
  request: APIRequestContext,
  made: Made,
  definition: Record<string, unknown>,
  input: unknown,
): Promise<{ run: Resource; steps: Resource[]; stepsRaw: ApiResult }> {
  const flow = await createFlow(request, admin, { definition });
  made.flows.push(flow.id);
  const runId = await launched(request, admin, flow.id, input);
  const run = await finishedRun(request, admin, runId);
  const steps = await runSteps(request, admin, runId);
  const stepsRaw = await call(request, admin, 'GET', `/api/flow-runs/${runId}/steps`);
  return { run, steps, stepsRaw };
}

/** The task result a one-task definition leaves at `$.result`. */
function resultOf(run: Resource): Record<string, unknown> {
  const result = outputOf(run).result;
  return isRecord(result) ? result : {};
}

/** An API on the echo host with `operations`, made by tenant A's admin. */
async function echoApi(
  request: APIRequestContext,
  made: Made,
  operations: unknown[],
  extra: Record<string, unknown> = {},
): Promise<Resource> {
  await approveEchoHost(request, admin);
  const api = await createApi(request, admin, { operations, ...extra });
  made.apis.push(api.id);
  return api;
}

test.describe('P6.10 API calls', forSlice('p6/10'), () => {
  const made: Made = { apis: [], flows: [], credentials: [], hosts: [] };

  test.afterEach(async ({ request }) => {
    for (const id of made.flows.splice(0)) await deleteFlow(request, admin, id);
    for (const id of made.apis.splice(0)) await deleteApi(request, admin, id);
    for (const id of made.credentials.splice(0)) await deleteCredential(request, admin, id);
    for (const id of made.hosts.splice(0)) await deleteEgressHost(request, admin, id);
  });

  test.describe('approved hosts', () => {
    test('an approved host needs MANAGE_EGRESS', async ({ request }) => {
      const asMember = need(member, 'MEMBER_TOKEN');
      const refused = await postEgressHost(request, asMember, { host: 'members-cannot.example.com' });
      expect(refused.status, show(refused)).toBe(403);
      const approved = await postEgressHost(request, admin, { host: 'approved.example.com' });
      expect(approved.status, show(approved)).toBe(201);
      made.hosts.push(resourceOf(approved).id);
      expect(resourceOf(approved).attributes.port).toBe(443);
    });

    test('an IP literal or a wildcard is refused', async ({ request }) => {
      for (const host of ['203.0.113.7', '*.example.com', '[2001:db8::1]', 'Upper.Example.com.']) {
        const refused = await postEgressHost(request, admin, { host });
        expect(refused.status, `${host}: ${show(refused)}`).toBe(400);
      }
    });

    test("a port outside the platform's allowed ports is refused", async ({ request }) => {
      const refused = await postEgressHost(request, admin, { host: 'ports.example.com', port: 8443 });
      expectError(refused, 400, 'portNotAllowed', '/data/attributes/port');
    });

    test('a host an API uses cannot be deleted', async ({ request }) => {
      const host = await approveEchoHost(request, admin);
      await echoApi(request, made, [echoGet()]);
      expectError(await deleteEgressHost(request, admin, host.id), 409, 'IN_USE');
    });

    test('a PAT cannot approve a host', async ({ request }) => {
      // ADMIN_PAT when the environment gives one; else the case mints a one-day PAT of the admin
      // with the admin's session and revokes it after (the gate's fixture gives none).
      let minted: string | null = null;
      let pat = adminPat;
      if (pat === null) {
        const expiresAt = new Date(Date.now() + 86_400_000).toISOString().replace(/\.\d{3}Z$/, 'Z');
        const made = await call(request, admin, 'POST', '/api/me/tokens', {
          data: { type: 'personal-access-tokens', attributes: { name: `acc-p610-pat-${Date.now()}`, expiresAt } },
        });
        expect(made.status, show(made)).toBe(201);
        const token = resourceOf(made).attributes.token;
        expect(typeof token, show(made)).toBe('string');
        minted = resourceOf(made).id;
        pat = { label: 'tenant A admin PAT', base: admin.base, token: token as string };
      }
      try {
        const refused = await postEgressHost(request, pat, { host: 'by-pat.example.com' });
        expectError(refused, 403, 'DESTRUCTIVE_NEEDS_SESSION');
      } finally {
        if (minted !== null) {
          const revoked = await call(request, admin, 'DELETE', `/api/me/tokens/${minted}`);
          expect(revoked.status, show(revoked)).toBe(204);
        }
      }
    });
  });

  test.describe('apis', () => {
    test('an API on a host that is not approved is refused', async ({ request }) => {
      const refused = await postApi(request, admin, { baseUrl: 'https://not-approved.example.com/v1' });
      expectError(refused, 400, 'egressHostNotApproved', '/data/attributes/baseUrl');
    });

    test('a plain http base URL is refused', async ({ request }) => {
      await approveEchoHost(request, admin);
      const refused = await postApi(request, admin, { baseUrl: `http://${ECHO_HOST}/echo` });
      expect(refused.status, show(refused)).toBe(400);
      expect(JSON.stringify(refused.body)).toContain('/data/attributes/baseUrl');
    });

    test('a credential bound to another base URL is refused', async ({ request }) => {
      await approveEchoHost(request, admin);
      const credential = await createCredential(request, admin, {
        credentialType: BEARER_TOKEN,
        properties: { baseUrl: `https://${ECHO_HOST}/other` },
        secret: { token: canary() },
      });
      made.credentials.push(credential.id);
      const refused = await postApi(request, admin, { credential: credential.attributes.name });
      expectError(refused, 400, 'credentialBindingMismatch', '/data/attributes/credential');
    });

    test('a credential of another type is refused', async ({ request }) => {
      await approveEchoHost(request, admin);
      const credential = await createCredential(request, admin, { secret: { token: canary() } });
      made.credentials.push(credential.id);
      const refused = await postApi(request, admin, { credential: credential.attributes.name });
      expectError(refused, 400, 'reference', '/data/attributes/credential');
    });

    test('an unknown method is refused', async ({ request }) => {
      await approveEchoHost(request, admin);
      const refused = await postApi(request, admin, { operations: [echoGet('trace-it', { method: 'TRACE' })] });
      expect(refused.status, show(refused)).toBe(400);
      expect(JSON.stringify(refused.body)).toContain('/data/attributes/operations/0/method');
    });

    test('a denied header is refused', async ({ request }) => {
      await approveEchoHost(request, admin);
      for (const name of ['Authorization', 'cookie', 'Host', 'Idempotency-Key', 'Proxy-Anything']) {
        const operation = echoGet('denied', {
          parameters: { path: { type: 'object', required: ['id'], properties: { id: { type: 'string' } } },
            headers: { type: 'object', properties: { [name]: { type: 'string' } } } },
        });
        const refused = await postApi(request, admin, { operations: [operation] });
        expectError(refused, 400, 'headerNotAllowed');
      }
    });

    test('a path template with a dot segment is refused', async ({ request }) => {
      await approveEchoHost(request, admin);
      for (const path of ['/a/../{id}', '/a/%2e%2E/{id}', '/a/./{id}', '/a//{id}', '/a/%2f/{id}']) {
        const refused = await postApi(request, admin, { operations: [echoGet('dots', { path })] });
        expectError(refused, 400, 'pathNotAllowed');
      }
    });

    test('a secret shorter than 8 bytes is refused', async ({ request }) => {
      await approveEchoHost(request, admin);
      const refused = await postCredential(request, admin, {
        credentialType: BEARER_TOKEN,
        properties: { baseUrl: ECHO_BASE },
        // Not a word an error detail uses ("is too short"): the check is that the value is not echoed.
        secret: { token: 'q7Xz4' },
      });
      expect(refused.status, show(refused)).toBe(400);
      expect(rawOf(refused).includes('q7Xz4')).toBe(false);
    });

    test('a member can neither read nor write APIs', async ({ request }) => {
      const asMember = need(member, 'MEMBER_TOKEN');
      const api = await echoApi(request, made, [echoGet()]);
      expect([403, 404]).toContain((await call(request, asMember, 'GET', `/api/apis/${api.id}`)).status);
      expect((await postApi(request, asMember, {})).status).toBe(403);
    });
  });

  test.describe('api tools', () => {
    test('each operation is a flow tool', async ({ request }) => {
      const api = await echoApi(request, made, [echoGet(), echoPost()]);
      const name = String(api.attributes.name);
      const get = await toolRow(request, admin, toolKey(name, 'get-item'));
      const post = await toolRow(request, admin, toolKey(name, 'create-item'));
      expect(get?.attributes.kind).toBe('api-operation');
      expect(get?.attributes.idempotent).toBe(true);
      expect(post?.attributes.idempotent).toBe(false);
      expect(get?.attributes.errors).toEqual(expect.arrayContaining([...API_ERRORS]));
      expect(isRecord(get?.attributes.inputSchema)).toBe(true);
      expect(isRecord(get?.attributes.outputSchema)).toBe(true);
    });

    test('an api tool cannot be written', async ({ request }) => {
      const api = await echoApi(request, made, [echoGet()]);
      const row = await toolRow(request, admin, toolKey(String(api.attributes.name), 'get-item'));
      expect(row).not.toBeNull();
      const patched = await call(request, admin, 'PATCH', `/api/flow-tools/${row?.id}`, {
        data: { type: 'flow-tools', id: row?.id, attributes: { displayName: 'Changed' } },
      });
      expect([403, 405], show(patched)).toContain(patched.status);
      const removed = await call(request, admin, 'DELETE', `/api/flow-tools/${row?.id}`);
      expect([403, 405], show(removed)).toContain(removed.status);
    });

    test('removing an operation a flow uses is refused', async ({ request }) => {
      const api = await echoApi(request, made, [echoGet(), echoPost()]);
      const tool = toolKey(String(api.attributes.name), 'get-item');
      const flow = await createFlow(request, admin, { definition: callDefinition(tool, { path: { id: '1' } }) });
      made.flows.push(flow.id);
      const narrowed = await call(request, admin, 'PATCH', `/api/apis/${api.id}`, {
        data: { type: 'apis', id: api.id, attributes: { operations: [echoPost()] } },
      });
      expectError(narrowed, 409, 'IN_USE');
      expectError(await call(request, admin, 'DELETE', `/api/apis/${api.id}`), 409, 'IN_USE');
    });
  });

  test.describe('calls', () => {
    test('a launched flow calls an operation with path, query and headers from $.input', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const api = await echoApi(request, made, [echoGet()]);
      const sent = tag();
      const { run } = await runOnce(
        request,
        made,
        callDefinition(toolKey(String(api.attributes.name), 'get-item'), {
          path: { 'id.$': '$.input.id' },
          query: { 'tags.$': '$.input.tags' },
          headers: { 'X-Acc-Tag': sent },
        }),
        { id: 'abc', tags: ['a', 'b'] },
      );
      expect(run.attributes.status, show({ status: 0, body: run.attributes, headers: {} })).toBe('SUCCEEDED');
      const result = resultOf(run);
      expect(result.status).toBe(200);
      const requests = await sentWith(request, sent);
      expect(requests).toHaveLength(1);
      expect(requests[0].method).toBe('GET');
      expect(requests[0].path).toBe('/echo/items/abc');
      expect(requests[0].query.tags).toEqual(['a', 'b']);
      expect(requests[0].headers.accept).toBe('application/json');
      expect(requests[0].headers.traceparent).toBeUndefined();
    });

    test('a map calls once per item from $.item, each with its own key', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const api = await echoApi(request, made, [echoGet('get-item', { idempotencyKey: true })]);
      const sent = tag();
      const items = [{ id: 'one' }, { id: 'two' }, { id: 'three' }];
      const { run } = await runOnce(request, made, mapDefinition(toolKey(String(api.attributes.name), 'get-item'), sent), {
        items,
      });
      expect(run.attributes.status).toBe('SUCCEEDED');
      const requests = await sentWith(request, sent);
      expect(requests.map((r) => r.path).sort()).toEqual(['/echo/items/one', '/echo/items/three', '/echo/items/two']);
      const keys = new Set(requests.map((r) => r.headers['idempotency-key']));
      expect(keys.size).toBe(3);
    });

    test('a POST sends the JSON body', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const api = await echoApi(request, made, [echoPost()]);
      const sent = tag();
      const { run } = await runOnce(
        request,
        made,
        callDefinition(toolKey(String(api.attributes.name), 'create-item'), {
          headers: { 'X-Acc-Tag': sent },
          body: { 'name.$': '$.input.name', fixed: 7 },
        }),
        { name: 'Ünïcode' },
      );
      expect(run.attributes.status).toBe('SUCCEEDED');
      const requests = await sentWith(request, sent);
      expect(requests[0].method).toBe('POST');
      expect(requests[0].headers['content-type']).toContain('application/json');
      expect(requests[0].body).toEqual({ name: 'Ünïcode', fixed: 7 });
      expect(typeof requests[0].headers['idempotency-key']).toBe('string');
    });

    test('a path value is one encoded segment', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const api = await echoApi(request, made, [echoGet()]);
      const sent = tag();
      await runOnce(
        request,
        made,
        callDefinition(toolKey(String(api.attributes.name), 'get-item'), {
          path: { id: 'a/b?c#d' },
          headers: { 'X-Acc-Tag': sent },
        }),
        {},
      );
      const requests = await sentWith(request, sent);
      expect(requests[0].path).toBe('/echo/items/a%2Fb%3Fc%23d');
    });

    test('a dot-segment path value fails ParametersInvalid and sends nothing', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const api = await echoApi(request, made, [echoGet()]);
      const sent = tag();
      const { run } = await runOnce(
        request,
        made,
        callDefinition(toolKey(String(api.attributes.name), 'get-item'), {
          path: { id: '..' },
          headers: { 'X-Acc-Tag': sent },
        }),
        {},
      );
      expect(run.attributes.status).toBe('FAILED');
      expect(errorNameOf(run)).toBe('States.ParametersInvalid');
      expect(await sentWith(request, sent)).toHaveLength(0);
    });

    test('a Host header from state fails ParametersInvalid and sends nothing', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const api = await echoApi(request, made, [echoGet()]);
      const sent = tag();
      const { run } = await runOnce(
        request,
        made,
        callDefinition(toolKey(String(api.attributes.name), 'get-item'), {
          path: { id: '1' },
          'headers.$': '$.input.headers',
        }),
        { headers: { Host: 'elsewhere.example.com', 'X-Acc-Tag': sent } },
      );
      expect(run.attributes.status).toBe('FAILED');
      expect(errorNameOf(run)).toBe('States.ParametersInvalid');
      expect(await sentWith(request, sent)).toHaveLength(0);
    });
  });

  test.describe('credentials', () => {
    async function withCredential(
      request: APIRequestContext,
      credentialType: string,
      properties: Record<string, unknown>,
      secret: Record<string, unknown>,
    ): Promise<string> {
      await approveEchoHost(request, admin);
      const credential = await createCredential(request, admin, {
        credentialType,
        properties: { baseUrl: ECHO_BASE, ...properties },
        secret,
      });
      made.credentials.push(credential.id);
      const api = await createApi(request, admin, {
        credential: credential.attributes.name,
        operations: [echoGet()],
      });
      made.apis.push(api.id);
      return toolKey(String(api.attributes.name), 'get-item');
    }

    test('an API key in the query reaches the API and nowhere else', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const key = canary();
      const tool = await withCredential(request, API_KEY, { in: 'query', name: 'api_key' }, { value: key });
      const sent = tag();
      const { run, stepsRaw } = await runOnce(
        request,
        made,
        callDefinition(tool, { path: { id: '1' }, headers: { 'X-Acc-Tag': sent } }),
        {},
      );
      expect(run.attributes.status).toBe('SUCCEEDED');
      const requests = await sentWith(request, sent);
      expect(requests[0].query.api_key).toBe(key);
      expect(JSON.stringify(run.attributes).includes(key)).toBe(false);
      expectNoLeak(stepsRaw, key);
    });

    test('an API key header with its prefix', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const key = canary();
      const tool = await withCredential(request, API_KEY, { in: 'header', name: 'X-Api-Key', prefix: 'Token ' }, { value: key });
      const sent = tag();
      await runOnce(request, made, callDefinition(tool, { path: { id: '1' }, headers: { 'X-Acc-Tag': sent } }), {});
      const requests = await sentWith(request, sent);
      expect(requests[0].headers['x-api-key']).toBe(`Token ${key}`);
    });

    test('a bearer token', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const token = canary();
      const tool = await withCredential(request, BEARER_TOKEN, {}, { token });
      const sent = tag();
      await runOnce(request, made, callDefinition(tool, { path: { id: '1' }, headers: { 'X-Acc-Tag': sent } }), {});
      const requests = await sentWith(request, sent);
      expect(requests[0].headers.authorization).toBe(`Bearer ${token}`);
    });

    test('basic auth', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const password = canary();
      const tool = await withCredential(request, BASIC_AUTH, {}, { username: 'acc-user', password });
      const sent = tag();
      await runOnce(request, made, callDefinition(tool, { path: { id: '1' }, headers: { 'X-Acc-Tag': sent } }), {});
      const requests = await sentWith(request, sent);
      const expected = Buffer.from(`acc-user:${password}`, 'utf8').toString('base64');
      expect(requests[0].headers.authorization).toBe(`Basic ${expected}`);
    });

    test('an echoed secret is redacted from the result and the step log', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const token = canary();
      const tool = await withCredential(request, BEARER_TOKEN, {}, { token });
      // The echo API answers the request's headers, the Authorization header included.
      const { run, stepsRaw } = await runOnce(request, made, callDefinition(tool, { path: { id: '1' } }), {});
      expect(run.attributes.status).toBe('SUCCEEDED');
      const raw = JSON.stringify(run.attributes);
      expect(raw.includes(token), 'the token leaked into the run').toBe(false);
      expect(raw).toContain('[REDACTED]');
      expectNoLeak(stepsRaw, token);
    });

    test('an escaped or encoded echo of the secret is redacted', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      // `/`, `+` and `"` differ in their JSON-escaped, percent-encoded and base64 forms (C12).
      const key = `${canary()}/+"`;
      const tool = await withCredential(request, API_KEY, { in: 'query', name: 'api_key' }, { value: key });
      // `echoQuery` makes the echo API answer the raw query string as well as the parsed one.
      const { run, stepsRaw } = await runOnce(
        request,
        made,
        callDefinition(tool, { path: { id: '1' }, query: { echoQuery: true } }),
        {},
      );
      expect(run.attributes.status).toBe('SUCCEEDED');
      const raw = JSON.stringify(run.attributes) + rawOf(stepsRaw);
      const forms = [
        key,
        JSON.stringify(key).slice(1, -1),
        encodeURIComponent(key),
        new URLSearchParams({ k: key }).toString().slice(2),
        Buffer.from(key, 'utf8').toString('base64'),
      ];
      for (const form of forms) expect(raw.includes(form), `a form of the key leaked: ${forms.indexOf(form)}`).toBe(false);
      expect(raw).toContain('[REDACTED]');
    });

    test('an inactive credential is CredentialUnavailable and nothing is sent', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await withCredential(request, BEARER_TOKEN, {}, { token: canary() });
      const credentialId = made.credentials[made.credentials.length - 1];
      const off = await call(request, admin, 'PATCH', `/api/credentials/${credentialId}`, {
        data: { type: 'credentials', id: credentialId, attributes: { active: false } },
      });
      expect(off.status, show(off)).toBe(200);
      const sent = tag();
      const { run } = await runOnce(request, made, callDefinition(tool, { path: { id: '1' }, headers: { 'X-Acc-Tag': sent } }), {});
      expect(run.attributes.status).toBe('FAILED');
      expect(errorNameOf(run)).toBe('Api.CredentialUnavailable');
      expect(await sentWith(request, sent)).toHaveLength(0);
    });
  });

  test.describe('answers', () => {
    async function getTool(request: APIRequestContext, extra: Record<string, unknown> = {}): Promise<string> {
      const api = await echoApi(request, made, [echoGet('get-item', extra)]);
      return toolKey(String(api.attributes.name), 'get-item');
    }

    test('a 404 is Api.ClientError and Catch takes it', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request);
      const { run } = await runOnce(
        request,
        made,
        callDefinition(tool, { path: { id: '1' }, query: { status: 404 } }, {
          catch: [{ errorEquals: ['Api.ClientError'], next: 'Caught' }],
          end: undefined,
          next: 'Caught',
        }),
        {},
      );
      expect(run.attributes.status).toBe('SUCCEEDED');
      const error = outputOf(run).error;
      expect(isRecord(error) && error.name).toBe('Api.ClientError');
      expect(isRecord(error) && String(error.cause)).toContain('404');
    });

    test('an accepted 404 is a result', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request, { acceptStatuses: ['2XX', 404] });
      const { run } = await runOnce(request, made, callDefinition(tool, { path: { id: '1' }, query: { status: 404 } }), {});
      expect(run.attributes.status).toBe('SUCCEEDED');
      expect(resultOf(run).status).toBe(404);
    });

    test('a 503 is retried by default on a GET and the run succeeds', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request);
      const sent = tag();
      // The stand-in answers `status` for the first `failTimes` requests of a tag, then 200 (C20).
      const { run, steps } = await runOnce(
        request,
        made,
        callDefinition(tool, { path: { id: '1' }, query: { status: 503, failTimes: 1 }, headers: { 'X-Acc-Tag': sent } }),
        {},
      );
      expect(run.attributes.status, JSON.stringify(steps.map((s) => s.attributes))).toBe('SUCCEEDED');
      expect((await sentWith(request, sent)).length).toBe(2);
    });

    test('a POST is not retried by default', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const api = await echoApi(request, made, [echoPost()]);
      const sent = tag();
      const { run } = await runOnce(
        request,
        made,
        callDefinition(toolKey(String(api.attributes.name), 'create-item'), {
          query: { status: 503 },
          headers: { 'X-Acc-Tag': sent },
          body: {},
        }),
        {},
      );
      expect(run.attributes.status).toBe('FAILED');
      expect(errorNameOf(run)).toBe('Api.ServerError');
      expect(await sentWith(request, sent)).toHaveLength(1);
    });

    test('a POST retried after a 503 carries a new Idempotency-Key per attempt', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const api = await echoApi(request, made, [echoPost()]);
      const sent = tag();
      await runOnce(
        request,
        made,
        callDefinition(
          toolKey(String(api.attributes.name), 'create-item'),
          { query: { status: 503 }, headers: { 'X-Acc-Tag': sent }, body: {} },
          { retry: [{ errorEquals: ['Api.ServerError'], maxRetries: 2, intervalSeconds: 1, backoffRate: 1 }] },
        ),
        {},
      );
      const requests = await sentWith(request, sent);
      // A 503 is a definite answer: each retry takes a key of its own (C9), so an API that stores
      // answers by key does not replay the failure.
      expect(requests).toHaveLength(3);
      expect(new Set(requests.map((r) => r.headers['idempotency-key'])).size).toBe(3);
    });

    test('a 429 is Api.RateLimited', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request, { retry: [] });
      const { run } = await runOnce(request, made, callDefinition(tool, { path: { id: '1' }, query: { status: 429 } }), {});
      expect(errorNameOf(run)).toBe('Api.RateLimited');
    });

    test('a redirect is not followed', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request);
      const sent = tag();
      const { run } = await runOnce(
        request,
        made,
        callDefinition(tool, { path: { id: '1' }, query: { redirect: '/echo/items/2' }, headers: { 'X-Acc-Tag': sent } }),
        {},
      );
      expect(errorNameOf(run)).toBe('Api.UnexpectedStatus');
      expect((await sentWith(request, sent)).map((r) => r.path)).toEqual(['/echo/items/1']);
    });

    test('a text answer is a string and binary is InvalidResponse', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request);
      const text = await runOnce(request, made, callDefinition(tool, { path: { id: '1' }, query: { type: 'text' } }), {});
      expect(typeof resultOf(text.run).body).toBe('string');
      const binary = await runOnce(request, made, callDefinition(tool, { path: { id: '1' }, query: { type: 'binary' } }), {});
      expect(errorNameOf(binary.run)).toBe('Api.InvalidResponse');
    });

    test('an answer over the cap is ResponseTooLarge', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request);
      const { run } = await runOnce(
        request,
        made,
        callDefinition(tool, { path: { id: '1' }, query: { size: 2 * 1024 * 1024 } }),
        {},
      );
      expect(errorNameOf(run)).toBe('Api.ResponseTooLarge');
    });

    test("a slow answer times out at the task's timeout", async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request, { retry: [] });
      const { run } = await runOnce(
        request,
        made,
        callDefinition(tool, { path: { id: '1' }, query: { delayMs: 10000 } }, { timeoutSeconds: 2 }),
        {},
      );
      expect(errorNameOf(run)).toBe('States.Timeout');
      // Measured from the run's own times, not the test's clock (queueing does not count).
      const ran = Date.parse(String(run.attributes.finishedAt)) - Date.parse(String(run.attributes.startedAt));
      expect(ran).toBeLessThan(9000);
    });

    test('an approved host that resolves to a private address is DestinationBlocked', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      // A second name of the stand-in that the stack resolves to its private address and lists in
      // no allowed-host list: the tenant's approval cannot open it.
      const approved = await postEgressHost(request, admin, { host: PRIVATE_HOST });
      expect(approved.status, show(approved)).toBe(201);
      made.hosts.push(resourceOf(approved).id);
      const api = await createApi(request, admin, { baseUrl: `https://${PRIVATE_HOST}/echo` });
      made.apis.unshift(api.id);
      const sent = tag();
      const { run } = await runOnce(
        request,
        made,
        callDefinition(toolKey(String(api.attributes.name), 'get-item'), {
          path: { id: '1' },
          headers: { 'X-Acc-Tag': sent },
        }),
        {},
      );
      expect(run.attributes.status).toBe('FAILED');
      expect(errorNameOf(run)).toBe('Api.DestinationBlocked');
      expect(await sentWith(request, sent)).toHaveLength(0);
    });

    test('only the listed response headers are kept', async ({ request }) => {
      test.skip(!hasStandIn, STAND_IN);
      const tool = await getTool(request, { response: { schema: { type: 'object' }, headers: ['content-type'] } });
      const { run } = await runOnce(request, made, callDefinition(tool, { path: { id: '1' } }), {});
      const headers = resultOf(run).headers;
      expect(isRecord(headers) ? Object.keys(headers) : []).toEqual(['content-type']);
    });
  });

  test.describe('isolation', () => {
    test("another tenant cannot see this tenant's APIs or hosts", async ({ request }) => {
      const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN');
      const api = await echoApi(request, made, [echoGet()]);
      const host = await approveEchoHost(request, admin);
      expect((await call(request, other, 'GET', `/api/apis/${api.id}`)).status).toBe(404);
      expect((await call(request, other, 'GET', `/api/egress-hosts/${host.id}`)).status).toBe(404);
      const listed = await call(request, other, 'GET', '/api/flow-tools?filter[kind][eq]=api-operation');
      expect(resourcesOf(listed).some((row) => String(row.attributes.key).includes(String(api.attributes.name)))).toBe(false);
      expect(rawOf(listed).includes(ECHO_BASE)).toBe(false);
    });

    test("another tenant's credential is a reference error", async ({ request }) => {
      const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN');
      await approveEchoHost(request, admin);
      const theirs = await createCredential(request, other, {
        credentialType: BEARER_TOKEN,
        properties: { baseUrl: ECHO_BASE },
        secret: { token: canary() },
      });
      try {
        const refused = await postApi(request, admin, { credential: theirs.attributes.name });
        expectError(refused, 400, 'reference', '/data/attributes/credential');
      } finally {
        await deleteCredential(request, other, theirs.id);
      }
    });
  });

  test('the APIs page is a seeded view for MANAGE_WORKFLOWS', async ({ request }) => {
    const rows = await call(request, admin, 'GET', '/api/ui-views?filter[name][eq]=core.apis');
    expect(rows.status, show(rows)).toBe(200);
    expect(resourcesOf(rows)).toHaveLength(1);
    const rendered = await call(request, admin, 'GET', '/api/ui-views/core.apis/render');
    expect(rendered.status, show(rendered)).toBe(200);
    const asMember = need(member, 'MEMBER_TOKEN');
    expectError(await call(request, asMember, 'GET', '/api/ui-views/core.apis/render'), 404, 'VIEW_NOT_FOUND');
  });

  test('a flow naming an unknown api tool is refused with FLOW_TOOL_UNKNOWN', async ({ request }) => {
    const refused = await postFlow(request, admin, { definition: callDefinition('api.no-such.op', {}) });
    expectError(refused, 422, 'FLOW_TOOL_UNKNOWN', '/data/attributes/definition/states/Call/tool');
  });
});
