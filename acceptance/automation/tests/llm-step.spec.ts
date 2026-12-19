/** P10.12 via the public flow and record APIs. Provider cases use compose/overlays/llm.yaml. */
import { expect, test, type APIRequestContext } from '@playwright/test';
import { createHash } from 'node:crypto';

import { admin, call, create, expectError, need, platformAdmin, resourceOf, resourcesOf, show, tenantB, uniqueName, until } from '../support/api';
import { snapshotTenantSetting, writeProtectedTenantSetting } from '../support/documents';
import { createFlow, deleteFlow, finishedRun, launched, outputOf } from '../support/flows';
import { forSlice } from '../support/slices';
import { createCredential } from '../support/vault';
import { registerSecret } from '../support/run-secrets';
import { setPlatformSetting } from '../support/platform-settings';

const host = 'llm.stand-in.test';
const providerAdmin = process.env.LLM_STAND_IN_ADMIN;

async function publishedPrompt(request: APIRequestContext, name: string, reviewRequired = false) {
  const created = await create(request, admin, '/api/llm-prompts', 'llm-prompts', {
    name, version: 1, status: 'DRAFT', user: 'Answer [acc:{{tag}}]', reviewRequired,
    variables: { type: 'object', required: ['tag'], properties: { tag: { type: 'string' } } },
    outputSchema: { type: 'object', required: ['answer'], properties: { answer: { type: 'string' } } },
  });
  expect(created.status, show(created)).toBe(201);
  const id = resourceOf(created).id;
  const published = await call(request, admin, 'PATCH', `/api/llm-prompts/${id}`, {
    data: { type: 'llm-prompts', id, attributes: { status: 'PUBLISHED' } },
  });
  expect(published.status, show(published)).toBe(200);
  return id;
}

// As in the platform-module suite, install the distribution's native MCP module through
// the public planning API before invoking the supported run_flow tool.
async function ensureMcp(request: APIRequestContext) {
  const installed = await call(request, admin, 'GET', '/api/tenant-modules?filter[moduleId]=kn-mcp');
  expect(installed.status, show(installed)).toBe(200);
  if (resourcesOf(installed).some((item) => item.attributes.moduleId === 'kn-mcp')) return;
  const versions = await call(request, admin, 'GET', '/api/module-versions?filter[moduleId]=kn-mcp');
  expect(versions.status, show(versions)).toBe(200);
  const version = resourcesOf(versions).find((item) => item.attributes.moduleId === 'kn-mcp');
  expect(version).toBeDefined();
  const relationship = { moduleVersion: { data: { type: 'module-versions', id: version!.id } } };
  const plan = await create(request, admin, '/api/tenant-module-plans', 'tenant-module-plans', { operation: 'install' }, relationship);
  expect(plan.status, show(plan)).toBe(200);
  const applied = await create(request, admin, '/api/tenant-module-applies', 'tenant-module-applies',
    { operation: 'install', planDigest: resourceOf(plan).id, allowDestructive: false }, relationship);
  expect(applied.status, show(applied)).toBe(201);
}

async function mcp(request: APIRequestContext, method: string, params?: Record<string, unknown>) {
  const response = await request.post(`${admin.base}/modules/kn-mcp`, {
    headers: {
      Authorization: `Bearer ${registerSecret(admin.token!)}`,
      Accept: 'application/json, text/event-stream',
      'MCP-Protocol-Version': '2025-11-25',
    },
    data: { jsonrpc: '2.0', id: 1, method, ...(params && { params }) },
  });
  expect(response.status(), await response.text()).toBe(200);
  const data = (await response.text()).split(/\r?\n/).find((line) => line.startsWith('data:'));
  expect(data).toBeDefined();
  const message = JSON.parse(data!.slice(5));
  expect(message.error).toBeUndefined();
  return message.result;
}

test.describe('P10.12 the LLM step', forSlice('p10/12'), () => {
  test('R3 the documented protocol catalog lists both shapes and serves typed resources', async ({ request }) => {
    const listed = await call(request, admin, 'GET', '/api/llm-protocols');
    expect(listed.status, show(listed)).toBe(200);
    const protocols = resourcesOf(listed);
    expect(protocols.map((protocol) => protocol.attributes.key).sort()).toEqual(['chat-completions', 'messages']);
    for (const protocol of protocols) {
      expect(protocol.id).toMatch(/^llp_[0-9A-Za-z]{22}$/);
      const shown = await call(request, admin, 'GET', `/api/llm-protocols/${protocol.id}`);
      expect(shown.status, show(shown)).toBe(200);
      expect(resourceOf(shown)).toEqual(protocol);
      expect(protocol.attributes.request).toMatchObject({ type: 'object' });
      expect(protocol.attributes.response).toMatchObject({ type: 'object' });
    }
    const write = await call(request, admin, 'DELETE', `/api/llm-protocols/${protocols[0].id}`);
    expect([403, 405], show(write)).toContain(write.status);

    const hash = createHash('sha256').update(uniqueName('llm-recording')).digest('hex');
    const imported = await create(request, admin, '/api/llm-recordings', 'llm-recordings', {
      requestHash: hash, protocol: 'messages', providerModel: 'acceptance', response: '{"answer":"imported"}',
    });
    expect(imported.status, show(imported)).toBe(201);
    const recordingId = resourceOf(imported).id;
    expect(recordingId).toMatch(/^lre_[0-9A-Za-z]{22}$/);
    try {
      const read = await call(request, admin, 'GET', `/api/llm-recordings/${recordingId}`);
      expect(read.status, show(read)).toBe(200);
      expect(resourceOf(read).attributes).toMatchObject({ requestHash: hash, source: 'IMPORTED', response: '{"answer":"imported"}' });
      const listedRecordings = await call(request, admin, 'GET', `/api/llm-recordings?filter[requestHash][eq]=${hash}`);
      expect(listedRecordings.status, show(listedRecordings)).toBe(200);
      expect(resourcesOf(listedRecordings).map((recording) => recording.id)).toEqual([recordingId]);
    } finally {
      const removed = await call(request, admin, 'DELETE', `/api/llm-recordings/${recordingId}`);
      expect(removed.status, show(removed)).toBe(204);
    }
  });

  test('the call log is read-only', async ({ request }) => {
    const list = await call(request, admin, 'GET', '/api/llm-calls');
    expect(list.status, show(list)).toBe(200);
    const write = await create(request, admin, '/api/llm-calls', 'llm-calls', { status: 'SUCCEEDED', attempt: 1 });
    expect([403, 405], show(write)).toContain(write.status);
  });

  test('a model whose host is not approved is refused', async ({ request }) => {
    const result = await create(request, admin, '/api/llm-models', 'llm-models', {
      name: uniqueName('unapproved').replace('_', '-'), displayName: 'Unapproved', protocol: 'messages',
      baseUrl: 'https://not-approved.invalid', model: 'any', credential: 'none',
    });
    expectError(result, 400, 'egressHostNotApproved');
  });

  test('R4 R5 versions are allocated and a published prompt version cannot be edited or deleted', async ({ request }) => {
    const name = uniqueName('acc-immutable').replace('_', '-');
    const id = await publishedPrompt(request, name);
    const edit = await call(request, admin, 'PATCH', `/api/llm-prompts/${id}`, {
      data: { type: 'llm-prompts', id, attributes: { user: 'Changed' } },
    });
    expectError(edit, 400, 'immutable', '/data/attributes/user');
    expect(id).toMatch(/^lpr_[0-9A-Za-z]{22}$/);
    const current = await call(request, admin, 'GET', `/api/llm-prompts/${id}`);
    expect(current.status, show(current)).toBe(200);
    expect(resourceOf(current).attributes).toMatchObject({ user: 'Answer [acc:{{tag}}]', version: 1, status: 'PUBLISHED' });
    const draft = await create(request, admin, '/api/llm-prompts', 'llm-prompts', { name, user: 'A second version' });
    expect(draft.status, show(draft)).toBe(201);
    expect(resourceOf(draft).attributes).toMatchObject({ version: 2, status: 'DRAFT' });
    const removed = await call(request, admin, 'DELETE', `/api/llm-prompts/${resourceOf(draft).id}`);
    expect(removed.status, show(removed)).toBe(204);
    const kept = await call(request, admin, 'DELETE', `/api/llm-prompts/${id}`);
    expectError(kept, 409, 'IN_USE');

  });

  test('R10, R17, R30 and R38 both protocols make an HTTPS call, then replay without egress', async ({ request }) => {
    test.skip(!providerAdmin, 'needs the LLM test overlay and LLM_STAND_IN_ADMIN');
    test.setTimeout(120_000);
    const operator = need(platformAdmin, 'needs a platform session to change the tenant LLM settings');
    const restoreEnabled = await snapshotTenantSetting(request, operator, 'llm.enabled');
    const restoreReplay = await snapshotTenantSetting(request, operator, 'llm.replay.mode');
    let restoreBudget: (() => Promise<void>) | undefined;
    const restoreQuota = await snapshotTenantSetting(request, operator, 'quota.llm-tokens-per-month');
    const prefix = uniqueName('llm').replace('_', '-');
    const origin = `https://${host}`;
    const credentialSecret = registerSecret(`${prefix}-test`);
    const flowIds: string[] = [];
    const tags: string[] = [];
    try {
      const existing = await call(request, admin, 'GET', `/api/egress-hosts?filter[host][eq]=${host}`);
      expect(existing.status, show(existing)).toBe(200);
      if (resourcesOf(existing).length === 0) {
        const allowed = await create(request, admin, '/api/egress-hosts', 'egress-hosts', { host, description: 'LLM acceptance fixture' });
        expect(allowed.status, show(allowed)).toBe(201);
      }
      await createCredential(request, admin, {
        name: prefix, credentialType: 'bearer-token', properties: { baseUrl: origin }, secret: { token: credentialSecret },
      });
      await publishedPrompt(request, prefix);
      await writeProtectedTenantSetting(request, operator, 'llm.enabled', true);
      await writeProtectedTenantSetting(request, operator, 'llm.replay.mode', 'record');
      for (const protocol of ['chat-completions', 'messages']) {
        const tag = `${prefix}-${protocol}`;
        tags.push(tag);
        const control = `${providerAdmin}/_admin/cases/${tag}`;
        expect((await request.put(control, { data: { output: { answer: protocol }, usage: { input: 3, output: 2 } } })).status()).toBe(200);
        const model = await create(request, admin, '/api/llm-models', 'llm-models', {
          name: tag, displayName: tag, protocol, baseUrl: origin, model: 'test-provider', credential: prefix,
          pricing: { currency: 'USD', inputPerMillionTokens: '1.00', outputPerMillionTokens: '2.00' },
        });
        expect(model.status, show(model)).toBe(201);
        const modelId = resourceOf(model).id;
        expect(modelId).toMatch(/^lmo_[0-9A-Za-z]{22}$/);
        const readModel = await call(request, admin, 'GET', `/api/llm-models/${modelId}`);
        expect(readModel.status, show(readModel)).toBe(200);
        expect(resourceOf(readModel).attributes).toMatchObject({ name: tag, protocol, credential: prefix });
        const flow = await createFlow(request, admin, {
          name: tag, displayName: tag, trigger: { type: 'manual', config: {} }, active: true,
          definition: { startAt: 'Call', states: { Call: {
            type: 'task', tool: 'llm.complete', parameters: { prompt: { name: prefix }, model: tag, variables: { tag }, ...(protocol === 'messages' ? { replay: false } : {}) },
            resultPath: '$.result', end: true,
          } } },
        });
        flowIds.push(flow.id);
        const run = await finishedRun(request, admin, await launched(request, admin, flow.id, {}));
        expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
        expect(outputOf(run)).toMatchObject({ result: { output: { answer: protocol }, replayed: false, cost: { amount: '0.000007', currency: 'USD' } } });
        const observed = await request.get(control);
        expect(observed.status()).toBe(200);
        const { requests } = await observed.json();
        expect(requests).toHaveLength(1);
        expect(requests[0]).toMatchObject({
          path: protocol === 'messages' ? '/v1/messages' : '/v1/chat/completions',
          headers: { authorization: `Bearer ${credentialSecret}` },
          body: { model: 'test-provider' },
        });
      }
      restoreBudget = await setPlatformSetting(request, operator, 'llm.max-calls-per-minute', 1);
      await writeProtectedTenantSetting(request, operator, 'quota.llm-tokens-per-month', 0);
      await writeProtectedTenantSetting(request, operator, 'llm.replay.mode', 'replay');
      for (const [index, flow] of flowIds.entries()) {
        const run = await finishedRun(request, admin, await launched(request, admin, flow, {}));
        expect(run.attributes.status, JSON.stringify(run.attributes.error)).toBe('SUCCEEDED');
        expect(outputOf(run)).toMatchObject({ result: { output: { answer: index === 0 ? 'chat-completions' : 'messages' }, replayed: true, cost: { amount: '0.000000', currency: 'USD' } } });
        const observed = await request.get(`${providerAdmin}/_admin/cases/${tags[index]}`);
        expect((await observed.json()).requests).toHaveLength(1);
      }
      const calls = await call(request, admin, 'GET', `/api/llm-calls?filter[status][eq]=REPLAYED&filter[promptName][eq]=${prefix}`);
      expect(calls.status, show(calls)).toBe(200);
      expect(resourcesOf(calls)).toHaveLength(2);
      for (const logged of resourcesOf(calls)) {
        expect(logged.id).toMatch(/^lca_[0-9A-Za-z]{22}$/);
        expect(logged.attributes).toMatchObject({ status: 'REPLAYED', replayed: true, cost: '0.000000' });
        const read = await call(request, admin, 'GET', `/api/llm-calls/${logged.id}`);
        expect(read.status, show(read)).toBe(200);
        expect(resourceOf(read)).toEqual(logged);
      }
      // A missing recording is a refusal even when the task explicitly asks to go live.
      const missTag = `${prefix}-miss`;
      tags.push(missTag);
      const missingControl = `${providerAdmin}/_admin/cases/${missTag}`;
      expect((await request.put(missingControl, { data: { output: { answer: 'must never be called' } } })).status()).toBe(200);
      const missing = await createFlow(request, admin, {
        name: missTag, displayName: missTag,
        definition: { startAt: 'Call', states: { Call: {
          type: 'task', tool: 'llm.complete', parameters: { prompt: { name: prefix }, model: tags[0], variables: { tag: missTag }, replay: false },
          end: true,
        } } },
      });
      flowIds.push(missing.id);
      const failed = await finishedRun(request, admin, await launched(request, admin, missing.id, {}));
      expect(failed.attributes.status).toBe('FAILED');
      expect(failed.attributes.error).toMatchObject({ name: 'Llm.ReplayMiss' });
      expect((await (await request.get(missingControl)).json()).requests).toHaveLength(0);

      await test.step('R33-R34 an agent can launch a replay flow but has no direct LLM tool', async () => {
        await ensureMcp(request);
        const catalog = await mcp(request, 'tools/list');
        expect(catalog.tools.map((tool: { name: string }) => tool.name)).toContain('run_flow');
        expect(catalog.tools.map((tool: { name: string }) => tool.name)).not.toContain('llm.complete');
        const launchable = await call(request, admin, 'GET', `/api/launchable-flows?filter[name][eq]=${tags[0]}`);
        expect(launchable.status, show(launchable)).toBe(200);
        expect(resourcesOf(launchable)[0].id).toBe(flowIds[0]);
        const projection = await call(request, admin, 'GET', `/api/launchable-flows/${flowIds[0]}`);
        expect(projection.status, show(projection)).toBe(200);
        expect(resourceOf(projection)).toEqual(resourcesOf(launchable)[0]);

        const firstPage = await call(request, admin, 'GET', '/api/launchable-flows?sort=name&page[size]=1');
        expect(firstPage.status, show(firstPage)).toBe(200);
        const first = resourcesOf(firstPage)[0];
        expect(first.id).toMatch(/^flw_/);
        expect(firstPage.body.links).toMatchObject({ next: expect.stringContaining(`page[after]=${first.id}`) });
        const secondPage = await call(request, admin, 'GET', `/api/launchable-flows?sort=name&page[size]=1&page[after]=${first.id}`);
        expect(secondPage.status, show(secondPage)).toBe(200);
        expect(resourcesOf(secondPage)[0].id).not.toBe(first.id);

        const result = await mcp(request, 'tools/call', { name: 'run_flow', arguments: { flow: tags[0], input: {}, waitSeconds: 25 } });
        expect(result.isError, JSON.stringify(result.structuredContent)).not.toBe(true);
        expect(result.structuredContent.data.attributes).toMatchObject({
          status: 'SUCCEEDED', output: { result: { output: { answer: 'chat-completions' }, replayed: true } },
        });
        const runs = await mcp(request, 'tools/call', { name: 'list_flow_runs', arguments: { flow: tags[0] } });
        expect(runs.isError, JSON.stringify(runs.structuredContent)).not.toBe(true);
        expect(runs.structuredContent.data).toEqual(expect.arrayContaining([
          expect.objectContaining({ id: result.structuredContent.data.id }),
        ]));

        expect((await (await request.get(`${providerAdmin}/_admin/cases/${tags[0]}`)).json()).requests).toHaveLength(1);
      });
    } finally {
      for (const id of flowIds) await deleteFlow(request, admin, id);
      for (const tag of tags) await request.delete(`${providerAdmin}/_admin/cases/${tag}`);
      await restoreQuota();
      if (restoreBudget) await restoreBudget();
      await restoreReplay();
      await restoreEnabled();
    }
  });

  test('R12 R13 R14 R16 R19 R21 provider refusals, repair, redaction and the value-free audit are observable', async ({ request }) => {
    test.skip(!providerAdmin, 'needs the dedicated HTTPS LLM provider overlay');
    test.setTimeout(120_000);
    const operator = need(platformAdmin, 'needs a platform session');
    const restoreEnabled = await snapshotTenantSetting(request, operator, 'llm.enabled');
    const restoreMode = await snapshotTenantSetting(request, operator, 'llm.replay.mode');
    const restoreContent = await snapshotTenantSetting(request, operator, 'llm.calls.record-content');
    const prefix = uniqueName('llm-fail').replace(/_/g, '-');
    const credential = registerSecret(`${prefix}-credential`);
    const flows: string[] = [];
    const tags: string[] = [];
    try {
      const existing = await call(request, admin, 'GET', `/api/egress-hosts?filter[host][eq]=${host}`);
      expect(existing.status, show(existing)).toBe(200);
      if (!resourcesOf(existing).length) {
        const allowed = await create(request, admin, '/api/egress-hosts', 'egress-hosts', { host, description: 'LLM acceptance fixture' });
        expect(allowed.status, show(allowed)).toBe(201);
      }
      await createCredential(request, admin, { name: prefix, credentialType: 'bearer-token', properties: { baseUrl: `https://${host}` }, secret: { token: credential } });
      const prompt = await publishedPrompt(request, prefix);
      const model = await create(request, admin, '/api/llm-models', 'llm-models', { name: prefix, displayName: prefix, protocol: 'chat-completions', baseUrl: `https://${host}`, model: 'fixture', credential: prefix, pricing: { currency: 'USD', inputPerMillionTokens: '1', outputPerMillionTokens: '2' } });
      expect(model.status, show(model)).toBe(201);
      await writeProtectedTenantSetting(request, operator, 'llm.enabled', true);
      await writeProtectedTenantSetting(request, operator, 'llm.replay.mode', 'off');
      await writeProtectedTenantSetting(request, operator, 'llm.calls.record-content', 'none');
      async function runCase(label: string, fixture: Record<string, unknown>, caught?: string) {
        const tag = `${prefix}-${label}`;
        tags.push(tag);
        const control = `${providerAdmin}/_admin/cases/${tag}`;
        expect((await request.put(control, { data: fixture })).status()).toBe(200);
        const task = { type: 'task', tool: 'llm.complete', parameters: { prompt: { name: prefix }, model: prefix, variables: { tag } }, resultPath: '$.result', end: true,
          ...(caught && { catch: [{ errorEquals: [caught], resultPath: '$.failure', next: 'Caught' }] }) };
        const flow = await createFlow(request, admin, { name: tag, displayName: tag, definition: { startAt: 'Call', states: { Call: task, ...(caught && { Caught: { type: 'succeed' } }) } } });
        flows.push(flow.id);
        const run = await finishedRun(request, admin, await launched(request, admin, flow.id, {}));
        const observed = await request.get(control);
        expect(observed.status()).toBe(200);
        return { run, requests: (await observed.json()).requests };
      }
      const invalid = await runCase('invalid', { output: { answer: 42 }, usage: { input: 3, output: 2 } });
      expect(invalid.run.attributes.status).toBe('FAILED');
      expect(invalid.run.attributes.error).toMatchObject({ name: 'Llm.OutputInvalid', cause: expect.stringContaining('/answer') });
      expect(invalid.requests).toHaveLength(2);
      expect(JSON.stringify(invalid.run.attributes.error)).not.toContain('42');
      for (const [status, name] of [[301, 'Llm.Unavailable'], [429, 'Llm.RateLimited'], [401, 'Llm.Refused'], [503, 'Llm.Unavailable']] as const) {
        const refused = await runCase(`status-${status}`, { status }, name);
        expect(refused.run.attributes.status).toBe('SUCCEEDED');
        expect(outputOf(refused.run).failure).toMatchObject({ name });
        expect(refused.requests).toHaveLength(1);
      }
      const echoed = await runCase('echo', { echoAuthorization: true });
      expect(echoed.run.attributes.status).toBe('SUCCEEDED');
      expect(JSON.stringify(outputOf(echoed.run))).not.toContain(credential);
      await writeProtectedTenantSetting(request, operator, 'llm.enabled', false);
      const disabled = await runCase('disabled', { output: { answer: 'never' } });
      expect(disabled.run.attributes.status).toBe('FAILED');
      expect(disabled.run.attributes.error).toMatchObject({ name: 'Llm.Disabled' });
      expect(disabled.requests).toHaveLength(0);
      const calls = await call(request, admin, 'GET', `/api/llm-calls?filter[promptName][eq]=${prefix}`);
      expect(calls.status, show(calls)).toBe(200);
      const rows = resourcesOf(calls);
      expect(rows).toHaveLength(7);
      const invalidRows = rows.filter(row => row.attributes.status === 'FAILED' && row.attributes.errorName === 'Llm.OutputInvalid');
      expect(invalidRows).toHaveLength(2);
      expect(invalidRows.every(row => Number(row.attributes.cost) > 0)).toBe(true);
      expect(new Set(invalidRows.map(row => row.attributes.requestHash)).size).toBe(2);
      for (const row of invalidRows) expect(row.attributes.responseHash).toMatch(/^[a-f0-9]{64}$/);
      for (const row of rows) {
        expect(row.attributes.requestHash).toMatch(/^[a-f0-9]{64}$/);
        expect(row.attributes.input ?? null).toBeNull();
        expect(row.attributes.output ?? null).toBeNull();
      }
      const audit = await until(async () => {
        const reply = await call(request, admin, 'GET', '/api/audit-events?filter[eventType][eq]=llm.call&sort=-occurredAt&page[size]=100');
        expect(reply.status, show(reply)).toBe(200);
        return resourcesOf(reply).filter(row => (row.attributes.details as {promptName?: string})?.promptName === prefix);
      }, rows => rows.length >= 7, 30_000);
      for (const event of audit) {
        expect(event.attributes.details).not.toHaveProperty('input');
        expect(event.attributes.details).not.toHaveProperty('output');
        expect(JSON.stringify(event.attributes.details)).not.toContain(credential);
      }
      if (tenantB) {
        const otherPrompt = await call(request, tenantB, 'GET', `/api/llm-prompts/${prompt}`);
        expect(otherPrompt.status, show(otherPrompt)).toBe(404);
        const otherCall = await call(request, tenantB, 'GET', `/api/llm-calls/${rows[0].id}`);
        expect(otherCall.status, show(otherCall)).toBe(404);
        const otherList = await call(request, tenantB, 'GET', `/api/llm-calls?filter[promptName][eq]=${prefix}`);
        expect(otherList.status, show(otherList)).toBe(200);
        expect(resourcesOf(otherList)).toHaveLength(0);
      }
    } finally {
      for (const id of flows) await deleteFlow(request, admin, id);
      for (const tag of tags) await request.delete(`${providerAdmin}/_admin/cases/${tag}`);
      await restoreContent();
      await restoreMode();
      await restoreEnabled();
    }
  });
});
