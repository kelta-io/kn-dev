// Spec p5/14: kn-mcp, the MCP server (Streamable HTTP, stateless), its record and schema tools and
// its resources. Kelta Next only; every case skips until the stack has built p5/14
// (support/slices.ts). The cases run in order: one disables and enables the install, another
// changes its settings and restores them. `OAuth` (spec p8/07 §6, `forSlice('p8/07')`) is the
// endpoint as an OAuth protected resource: its challenge, its protected-resource metadata and a
// URL client's resource token (support/mcp-oauth.ts); its `beforeAll` upgrades an install older
// than 1.5.0, and it needs the client document host (compose.p8.test.yaml).
import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, isRecord, member, need, resourceOf, resourcesOf, show, tenantB, uniqueName, until, type Client } from '../support/api';
import {
  callTool,
  collectionEnum,
  documentOf,
  dropScratch,
  endpoint,
  ensureInstalled,
  expectToolError,
  grant,
  initializeParams,
  installApply,
  mcpVersionId,
  mintPat,
  PROTOCOL,
  profileId,
  resultOf,
  rpc,
  rpcErrorOf,
  scratchCollection,
  send,
  setEnabled,
  setSettings,
  settingsOf,
  toolsOf,
  type Scratch,
} from '../support/mcp';
import {
  challengeOf,
  ensureFlagged,
  fetchAnonymous,
  issuerOf,
  metadataUrl,
  resourceToken,
  settle,
  slugOf,
  withdrawConsent,
} from '../support/mcp-oauth';
import { forSlice } from '../support/slices';

const TOOLS = [
  'create_record',
  'delete_record',
  'describe_collection',
  'get_record',
  'list_collections',
  'list_records',
  'update_record',
].sort();

test.describe('P5.14 kn-mcp', forSlice('p5/14'), () => {
  test.describe.configure({ mode: 'serial' });

  let installId: string;
  let scratch: Scratch | null = null;
  const grants: string[] = [];

  test.beforeAll(async ({ request }) => {
    installId = await ensureInstalled(request, admin);
    // History on: the via-kn-mcp case reads the record's history.
    scratch = await scratchCollection(request, admin, uniqueName('acc_mcp'), ['title', 'secret'], true);
  });

  test.afterAll(async ({ request }) => {
    for (const [collection, id] of grants.map((entry) => entry.split(' '))) {
      await call(request, admin, 'DELETE', `/api/${collection}/${id}`);
    }
    await dropScratch(request, admin, scratch);
  });

  function sc(): Scratch {
    expect(scratch).not.toBeNull();
    return scratch as Scratch;
  }

  async function createThrough(request: APIRequestContext, client: Client, title: string, secret = 's'): Promise<string> {
    const created = documentOf(await callTool(request, client, 'create_record', { collection: sc().name, attributes: { title, secret } }));
    expect(isRecord(created.data), JSON.stringify(created)).toBe(true);
    return String((created.data as Record<string, unknown>).id);
  }

  // -------------------------------------------------------------------------------------------
  // Transport (C8, C9)
  // -------------------------------------------------------------------------------------------

  test('initialize answers in one event stream with no session id', async ({ request }) => {
    const answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'initialize', params: initializeParams() }), {
      protocolVersion: null,
    });
    expect(answer.status, answer.text).toBe(200);
    expect(answer.headers['content-type'] ?? '').toMatch(/^text\/event-stream/);
    expect(answer.headers['mcp-session-id']).toBeUndefined();
    expect(answer.message?.id).toBe(1);
  });

  test('a request without initialize first is answered', async ({ request }) => {
    const tools = await toolsOf(request, admin);
    expect(tools.length).toBeGreaterThan(0);
  });

  test('a notification is accepted with 202 and no body', async ({ request }) => {
    const answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', method: 'notifications/initialized' }));
    expect(answer.status, answer.text).toBe(202);
    expect(answer.text).toBe('');
  });

  test('GET is 405 and DELETE is 404', async ({ request }) => {
    expect((await send(request, admin, undefined, { method: 'GET' })).status).toBe(405);
    expect((await send(request, admin, undefined, { method: 'DELETE' })).status).toBe(404);
  });

  test('a batch, malformed JSON and an empty body are 400 with JSON-RPC errors', async ({ request }) => {
    const batch = await send(request, admin, JSON.stringify([{ jsonrpc: '2.0', id: 1, method: 'ping' }]));
    expect(batch.status, batch.text).toBe(400);
    expect(rpcErrorOf(batch.message).code).toBe(-32600);
    const malformed = await send(request, admin, '{"jsonrpc": "2.0", "id": 1,');
    expect(malformed.status, malformed.text).toBe(400);
    expect(rpcErrorOf(malformed.message).code).toBe(-32700);
    const empty = await send(request, admin, '');
    expect(empty.status, empty.text).toBe(400);
    expect(rpcErrorOf(empty.message).code).toBe(-32600);
  });

  test('an Accept without text/event-stream is 406', async ({ request }) => {
    const answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }), { accept: 'application/json' });
    expect(answer.status, answer.text).toBe(406);
  });

  test('initialize answers capabilities, server info and instructions', async ({ request }) => {
    const result = resultOf(await rpc(request, admin, 'initialize', initializeParams(), { protocolVersion: null }));
    expect(result.protocolVersion).toBe(PROTOCOL);
    expect(result.capabilities).toEqual({ tools: { listChanged: false }, resources: { subscribe: false, listChanged: false } });
    expect(isRecord(result.serverInfo) && result.serverInfo.name).toBe('kn-mcp');
    expect(typeof result.instructions).toBe('string');
    expect(String(result.instructions).length).toBeGreaterThan(0);
  });

  test('an unsupported requested version is answered with the newest', async ({ request }) => {
    const result = resultOf(await rpc(request, admin, 'initialize', initializeParams('1999-01-01'), { protocolVersion: null }));
    expect(result.protocolVersion).toBe(PROTOCOL);
  });

  test('an unsupported MCP-Protocol-Version header is 400', async ({ request }) => {
    const answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }), { protocolVersion: '1999-01-01' });
    expect(answer.status, answer.text).toBe(400);
  });

  test('ping answers an empty result and an unknown method is -32601', async ({ request }) => {
    expect(resultOf(await rpc(request, admin, 'ping'))).toEqual({});
    expect(rpcErrorOf(await rpc(request, admin, 'prompts/list')).code).toBe(-32601);
  });

  // -------------------------------------------------------------------------------------------
  // Bearer tokens and the install (C1, C5, C10)
  // -------------------------------------------------------------------------------------------

  test('no bearer token is 401 with WWW-Authenticate', async ({ request }) => {
    const answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }), { token: null });
    expect(answer.status).toBe(401);
    expect(answer.headers['www-authenticate'] ?? '').toMatch(/^Bearer/);
  });

  test('a personal access token is admitted', async ({ request }) => {
    const pat = await mintPat(request, admin, new Date(Date.now() + 3_600_000));
    try {
      expect(resultOf(await rpc(request, admin, 'ping', undefined, { token: pat.token }))).toEqual({});
    } finally {
      await call(request, admin, 'DELETE', `/api/me/tokens/${pat.id}`);
    }
  });

  test('a revoked personal access token is 401', async ({ request }) => {
    const pat = await mintPat(request, admin, new Date(Date.now() + 3_600_000));
    expect(resultOf(await rpc(request, admin, 'ping', undefined, { token: pat.token }))).toEqual({});
    const revoked = await call(request, admin, 'DELETE', `/api/me/tokens/${pat.id}`);
    expect(revoked.status, show(revoked)).toBe(204);
    const deadline = Date.now() + 10_000;
    let answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }), { token: pat.token });
    while (answer.status !== 401 && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 250));
      answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }), { token: pat.token });
    }
    expect(answer.status, answer.text).toBe(401);
  });

  test('an expired personal access token is 401', async ({ request }) => {
    const pat = await mintPat(request, admin, new Date(Date.now() + 3_000));
    await new Promise((resolve) => setTimeout(resolve, 4_500));
    const answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }), { token: pat.token });
    expect(answer.status, answer.text).toBe(401);
    await call(request, admin, 'DELETE', `/api/me/tokens/${pat.id}`);
  });

  test("another tenant's token at this tenant's endpoint is 401", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are required');
    const answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }), { token: other.token });
    expect(answer.status, answer.text).toBe(401);
  });

  test('a disabled install is 404 until it is enabled again', async ({ request }) => {
    await setEnabled(request, admin, installId, false);
    try {
      const deadline = Date.now() + 15_000;
      let answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }));
      while (answer.status !== 404 && Date.now() < deadline) {
        await new Promise((resolve) => setTimeout(resolve, 250));
        answer = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }));
      }
      expect(answer.status, answer.text).toBe(404);
    } finally {
      await setEnabled(request, admin, installId, true);
    }
    const deadline = Date.now() + 15_000;
    let back = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }));
    while (back.status !== 200 && Date.now() < deadline) {
      await new Promise((resolve) => setTimeout(resolve, 250));
      back = await send(request, admin, JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' }));
    }
    expect(back.status, back.text).toBe(200);
  });

  test('kn-mcp is a platform version a tenant installs, and its consent record shows the acting route and the user-collection grant', async ({ request }) => {
    const versionId = await mcpVersionId(request, admin);
    const version = await call(request, admin, 'GET', `/api/module-versions/${versionId}`);
    expect(version.status, show(version)).toBe(200);
    expect(resourceOf(version).attributes.tier).toBe('tenant');
    expect(resourceOf(version).meta?.source ?? resourceOf(version).attributes.source).toBe('platform');
    // kn-mcp is installed already (beforeAll), so its plan is 409 MODULE_ALREADY_INSTALLED (spec p4/03 C2):
    // the consent it was installed with is the apply row (spec p4/03 C3, p5/01 C4).
    const consent = await installApply(request, admin);
    const capabilities = Array.isArray(consent.capabilities) ? consent.capabilities.filter(isRecord) : [];
    expect(capabilities.some((entry) => entry.kind === 'route' && entry.key === 'mcp'), JSON.stringify(consent)).toBe(true);
    expect(JSON.stringify(consent)).toContain('userCollections');
  });

  // -------------------------------------------------------------------------------------------
  // Tools (C11–C14)
  // -------------------------------------------------------------------------------------------

  test('tools/list lists seven tools whose collection enums name the caller\'s collections', async ({ request }) => {
    const tools = await toolsOf(request, admin);
    // Slices p5/15 and p5/16 add tools: the seven record tools are listed, beside any others.
    const names = tools.map((tool) => tool.name);
    for (const name of TOOLS) expect(names, name).toContain(name);
    for (const name of ['list_records', 'get_record', 'create_record', 'update_record', 'delete_record', 'describe_collection']) {
      expect(collectionEnum(tools, name), name).toContain(sc().name);
    }
    const byName = new Map(tools.map((tool) => [tool.name, tool]));
    expect(byName.get('list_records')?.annotations?.readOnlyHint).toBe(true);
    expect(byName.get('delete_record')?.annotations?.destructiveHint).toBe(true);
    expect(byName.get('create_record')?.annotations?.destructiveHint).toBe(false);
    expect(byName.get('list_records')?.inputSchema.additionalProperties).toBe(false);
  });

  test('a collection created a moment ago is in the next catalog', async ({ request }) => {
    const fresh = await scratchCollection(request, admin, uniqueName('acc_mcp_new'), ['name']);
    try {
      expect(collectionEnum(await toolsOf(request, admin), 'list_records')).toContain(fresh.name);
    } finally {
      await dropScratch(request, admin, fresh);
    }
  });

  test('list_records passes filter, sort, fields and page', async ({ request }) => {
    await createThrough(request, admin, 'mcp-b');
    await createThrough(request, admin, 'mcp-a');
    await createThrough(request, admin, 'mcp-c');
    const listed = documentOf(
      await callTool(request, admin, 'list_records', {
        collection: sc().name,
        filter: { title: { starts: 'mcp-' } },
        sort: ['-title'],
        fields: ['title'],
        page: { size: 2 },
      }),
    );
    const rows = (listed.data as Record<string, unknown>[]).map((row) => row.attributes as Record<string, unknown>);
    expect(rows.map((row) => row.title)).toEqual(['mcp-c', 'mcp-b']);
    expect(Object.keys(rows[0])).toEqual(['title']);
  });

  test('get_record, update_record and delete_record round-trip one record', async ({ request }) => {
    const id = await createThrough(request, admin, 'mcp-round');
    const got = documentOf(await callTool(request, admin, 'get_record', { collection: sc().name, id }));
    expect(((got.data as Record<string, unknown>).attributes as Record<string, unknown>).title).toBe('mcp-round');
    const updated = documentOf(await callTool(request, admin, 'update_record', { collection: sc().name, id, attributes: { title: 'mcp-round-2' } }));
    expect(((updated.data as Record<string, unknown>).attributes as Record<string, unknown>).title).toBe('mcp-round-2');
    const deleted = documentOf(await callTool(request, admin, 'delete_record', { collection: sc().name, id }));
    expect(deleted.deleted).toEqual({ type: sc().name, id });
    expectToolError(await callTool(request, admin, 'get_record', { collection: sc().name, id }), 404);
  });

  test('a platform 400 is a tool error with the JSON:API errors', async ({ request }) => {
    const result = await callTool(request, admin, 'list_records', { collection: sc().name, filter: { nosuchfield: 'x' } });
    const error = expectToolError(result, 400);
    expect(isRecord(error.source), JSON.stringify(error)).toBe(true);
    expect(result.content.some((item) => isRecord(item) && item.type === 'text')).toBe(true);
  });

  test('an argument outside the schema is a tool error and an unknown tool is -32602', async ({ request }) => {
    expectToolError(await callTool(request, admin, 'list_records', { collection: 'no_such_collection_here' }), 400, 'INVALID_ARGUMENT');
    expectToolError(await callTool(request, admin, 'list_records', {}), 400, 'INVALID_ARGUMENT');
    expectToolError(await callTool(request, admin, 'update_record', { collection: sc().name, id: '00000000-0000-7000-8000-000000000000' }), 400, 'INVALID_ARGUMENT');
    const unknown = await rpc(request, admin, 'tools/call', { name: 'no_such_tool', arguments: {} });
    expect(rpcErrorOf(unknown).code).toBe(-32602);
  });

  test('a result over max-result-bytes is RESULT_TOO_LARGE', async ({ request }) => {
    const big = await scratchCollection(request, admin, uniqueName('acc_mcp_big'), ['title']);
    const before = await settingsOf(request, admin, installId);
    try {
      for (let index = 0; index < 40; index += 1) {
        const created = await call(request, admin, 'POST', `/api/${big.name}`, { data: { type: big.name, attributes: { title: `${'y'.repeat(2000)}-${index}` } } });
        expect(created.status, show(created)).toBe(201);
      }
      await setSettings(request, admin, installId, { ...before, 'max-result-bytes': 65536 });
      const error = expectToolError(await callTool(request, admin, 'list_records', { collection: big.name, page: { size: 200 } }), 413, 'RESULT_TOO_LARGE');
      expect(isRecord(error.meta) && error.meta.maxBytes).toBe(65536);
    } finally {
      await setSettings(request, admin, installId, before);
      await dropScratch(request, admin, big);
    }
  });

  test("a record created through a tool is the caller's, via kn-mcp, in its history", async ({ request }) => {
    const id = await createThrough(request, admin, 'mcp-history');
    const me = await call(request, admin, 'GET', '/api/me');
    expect(me.status, show(me)).toBe(200);
    const userId = resourceOf(me).id;
    const record = await call(request, admin, 'GET', `/api/${sc().name}/${id}`);
    expect(resourceOf(record).relationships?.createdBy?.data).toEqual({ type: 'users', id: userId });
    const history = await call(request, admin, 'GET', `/api/${sc().name}/${id}/_history`);
    expect(history.status, show(history)).toBe(200);
    const versions = resourcesOf(history);
    expect(versions.length).toBeGreaterThan(0);
    expect(versions[0].relationships?.changedBy?.data).toEqual({ type: 'users', id: userId });
    const via = versions[0].relationships?.changedVia?.data;
    expect(isRecord(via) && via.type, show(history)).toBe('users');
    expect(isRecord(via) && via.id).not.toBe(userId);
    const principalId = isRecord(via) ? via.id : '';
    const audited = await until(
      () => call(request, admin, 'GET', `/api/audit-events?sort=-createdAt&page[size]=50`),
      (listed) =>
        resourcesOf(listed).some((event) => {
          const actor = event.attributes.actor;
          return isRecord(actor) && actor.userId === userId && isRecord(actor.via) && actor.via.userId === principalId;
        }),
      15_000,
    );
    expect(audited.status, show(audited)).toBe(200);
  });

  test("another tenant's collection is in no enum and its record is not found", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are required');
    const theirs = await scratchCollection(request, other, uniqueName('acc_mcp_b'), ['title']);
    try {
      const created = await call(request, other, 'POST', `/api/${theirs.name}`, { data: { type: theirs.name, attributes: { title: 'theirs' } } });
      expect(created.status, show(created)).toBe(201);
      const tools = await toolsOf(request, admin);
      for (const name of ['list_records', 'get_record', 'describe_collection']) expect(collectionEnum(tools, name)).not.toContain(theirs.name);
      expectToolError(await callTool(request, admin, 'describe_collection', { collection: theirs.name }), 400, 'INVALID_ARGUMENT');
      expectToolError(await callTool(request, admin, 'list_records', { collection: theirs.name }), 400, 'INVALID_ARGUMENT');
      expect(rpcErrorOf(await rpc(request, admin, 'resources/read', { uri: `kn://collections/${theirs.name}` })).code).toBe(-32002);
      expectToolError(await callTool(request, admin, 'get_record', { collection: sc().name, id: resourceOf(created).id }), 404);
    } finally {
      await dropScratch(request, other, theirs);
    }
  });

  // -------------------------------------------------------------------------------------------
  // The member (C11): field security and actions follow the caller
  // -------------------------------------------------------------------------------------------

  test.describe('as a Standard User', () => {
    test.beforeAll(async ({ request }) => {
      if (member === null) return;
      const standard = await profileId(request, admin, 'Standard User');
      grants.push(
        `profile-object-permissions ${await grant(request, admin, 'profile-object-permissions', {
          profileId: standard,
          collectionId: sc().id,
          canCreate: false,
          canRead: true,
          canEdit: false,
          canDelete: false,
        })}`,
      );
      grants.push(
        `profile-field-permissions ${await grant(request, admin, 'profile-field-permissions', {
          profileId: standard,
          fieldId: sc().fieldIds.secret,
          visibility: 'HIDDEN',
        })}`,
      );
    });

    test('a field the caller cannot read is absent from the schema, the records and the filter', async ({ request }) => {
      const reader = need(member, 'MEMBER_TOKEN is required');
      await createThrough(request, admin, 'mcp-member', 'hidden-value');
      const described = documentOf(await callTool(request, reader, 'describe_collection', { collection: sc().name }));
      expect(JSON.stringify(described)).not.toContain('"secret"');
      const listed = documentOf(await callTool(request, reader, 'list_records', { collection: sc().name }));
      expect(JSON.stringify(listed)).not.toContain('hidden-value');
      expect(JSON.stringify(listed)).toContain('mcp-member');
      // Spec p2/24 rule 3: a filter on a field the caller cannot read is 403 FORBIDDEN, the same
      // answer whether a value matches or not; kn-mcp passes core's error through (p5/14 C13).
      expectToolError(await callTool(request, reader, 'list_records', { collection: sc().name, filter: { secret: 'hidden-value' } }), 403, 'FORBIDDEN');
      const resource = resultOf(await rpc(request, reader, 'resources/read', { uri: `kn://collections/${sc().name}` }));
      expect(JSON.stringify(resource)).not.toContain('"secret"');
    });

    test("the member's write tools leave out a collection the member may only read", async ({ request }) => {
      const reader = need(member, 'MEMBER_TOKEN is required');
      const tools = await toolsOf(request, reader);
      expect(collectionEnum(tools, 'list_records')).toContain(sc().name);
      for (const name of ['create_record', 'update_record', 'delete_record']) expect(collectionEnum(tools, name), name).not.toContain(sc().name);
    });
  });

  // -------------------------------------------------------------------------------------------
  // Resources (C15, C16)
  // -------------------------------------------------------------------------------------------

  test('resources list the docs and the collections, and a template names each collection', async ({ request }) => {
    const listed = resultOf(await rpc(request, admin, 'resources/list'));
    const uris = (listed.resources as Record<string, unknown>[]).map((resource) => resource.uri);
    expect(uris).toEqual(expect.arrayContaining(['kn://collections', 'kn://docs/api', 'kn://docs/records', 'kn://docs/collections']));
    expect(uris).not.toContain('kn://openapi.json');
    const templates = resultOf(await rpc(request, admin, 'resources/templates/list'));
    expect((templates.resourceTemplates as Record<string, unknown>[]).map((template) => template.uriTemplate)).toContain('kn://collections/{name}');
    const collections = resultOf(await rpc(request, admin, 'resources/read', { uri: 'kn://collections' }));
    expect(JSON.stringify(collections)).toContain(sc().name);
  });

  test('a doc reads as markdown', async ({ request }) => {
    const read = resultOf(await rpc(request, admin, 'resources/read', { uri: 'kn://docs/api' }));
    const contents = (read.contents as Record<string, unknown>[])[0];
    expect(contents.uri).toBe('kn://docs/api');
    expect(contents.mimeType).toBe('text/markdown');
    expect(String(contents.text).length).toBeGreaterThan(100);
  });

  test("a collection resource is the caller's view, and an unknown one is -32002", async ({ request }) => {
    const read = resultOf(await rpc(request, admin, 'resources/read', { uri: `kn://collections/${sc().name}` }));
    const contents = (read.contents as Record<string, unknown>[])[0];
    expect(contents.mimeType).toBe('application/json');
    expect(String(contents.text)).toContain('"secret"');
    expect(rpcErrorOf(await rpc(request, admin, 'resources/read', { uri: 'kn://collections/no_such_collection_here' })).code).toBe(-32002);
    expect(rpcErrorOf(await rpc(request, admin, 'resources/read', { uri: 'kn://docs/no-such-topic' })).code).toBe(-32002);
  });

  // -------------------------------------------------------------------------------------------
  // OAuth discovery (spec p8/07 C3–C6, C18)
  // -------------------------------------------------------------------------------------------

  test.describe('OAuth', forSlice('p8/07'), () => {
    const ping = JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'ping' });
    const clients: string[] = [];

    test.beforeAll(async ({ request }) => {
      installId = await ensureFlagged(request, admin);
    });

    test.afterAll(async ({ request }) => {
      for (const clientId of clients) await withdrawConsent(request, admin, clientId);
    });

    test('a request without a token is 401 with resource_metadata', async ({ request }) => {
      const answer = await send(request, admin, ping, { token: null });
      expect(answer.status, answer.text).toBe(401);
      const challenge = challengeOf(answer.headers['www-authenticate']);
      expect(challenge.scheme).toBe('Bearer');
      expect(challenge.resourceMetadata).toBe(metadataUrl(admin, 'kn-mcp'));
      expect(challenge.error, 'no token, no error').toBeNull();
    });

    test("a bad or expired token's 401 carries invalid_token and resource_metadata", async ({ request }) => {
      const bad = await send(request, admin, ping, { token: 'kn-acceptance-not-a-token' });
      expect(bad.status, bad.text).toBe(401);
      expect(challengeOf(bad.headers['www-authenticate'])).toEqual({ scheme: 'Bearer', resourceMetadata: metadataUrl(admin, 'kn-mcp'), error: 'invalid_token' });
      const pat = await mintPat(request, admin, new Date(Date.now() + 3_000));
      try {
        await new Promise((resolve) => setTimeout(resolve, 4_500));
        const expired = await send(request, admin, ping, { token: pat.token });
        expect(expired.status, expired.text).toBe(401);
        expect(challengeOf(expired.headers['www-authenticate'])).toEqual({ scheme: 'Bearer', resourceMetadata: metadataUrl(admin, 'kn-mcp'), error: 'invalid_token' });
      } finally {
        await call(request, admin, 'DELETE', `/api/me/tokens/${pat.id}`);
      }
    });

    test('the protected resource metadata names the resource and the tenant issuer', async ({ request }) => {
      const url = metadataUrl(admin, 'kn-mcp');
      const read = await fetchAnonymous(request, url, { Origin: 'https://agent.example.test' });
      expect(read.status, JSON.stringify(read.body)).toBe(200);
      expect(read.headers['content-type'] ?? '').toMatch(/^application\/json/);
      expect(read.headers['cache-control']).toBe('public, max-age=300');
      expect(read.headers['access-control-allow-origin']).toBe('*');
      expect(read.headers['access-control-allow-credentials']).toBeUndefined();
      expect(read.body).toEqual({ resource: endpoint(admin), authorization_servers: [issuerOf(admin)], bearer_methods_supported: ['header'] });
      expect(isRecord(read.body) && 'scopes_supported' in read.body, 'no scopes_supported').toBe(false);
      const preflight = await fetchAnonymous(request, url, {
        Origin: 'https://agent.example.test',
        'Access-Control-Request-Method': 'GET',
      }, 'OPTIONS');
      expect([200, 204], `preflight ${preflight.status}`).toContain(preflight.status);
      expect(preflight.headers['access-control-allow-origin']).toBe('*');
      const slash = await fetchAnonymous(request, `${url}/`);
      expect(slash.status, 'one trailing slash is the same document').toBe(200);
      expect(slash.body).toEqual(read.body);
      const issuer = await fetchAnonymous(request, `${issuerOf(admin)}/.well-known/openid-configuration`);
      expect(issuer.status).toBe(200);
      expect(isRecord(issuer.body) && issuer.body.issuer).toBe(issuerOf(admin));
    });

    test('an unknown module, an unflagged route, another slug and the root are 404', async ({ request }) => {
      const origin = new URL(admin.base).origin;
      for (const [what, url] of [
        ['an unknown module', metadataUrl(admin, 'no-such-module')],
        ['an unknown route of kn-mcp', metadataUrl(admin, 'kn-mcp/other')],
        ["kn-observability's request log, a route without oauthResource", metadataUrl(admin, 'kn-observability/requests')],
        ['another slug', metadataUrl(admin, 'kn-mcp', `no-such-tenant-${uniqueName('p807').slice(-8)}`)],
        ['the origin root', `${origin}/.well-known/oauth-protected-resource`],
      ] as const) {
        const read = await fetchAnonymous(request, url);
        expect(read.status, `${what}: ${JSON.stringify(read.body)}`).toBe(404);
      }
      expect(slugOf(admin)).not.toBe('');
    });

    test("a disabled install's metadata is 404", async ({ request }) => {
      const url = metadataUrl(admin, 'kn-mcp');
      await setEnabled(request, admin, installId, false);
      try {
        const gone = await settle(() => fetchAnonymous(request, url), (read) => read.status === 404);
        expect(gone.status, 'a disabled install has no resource').toBe(404);
      } finally {
        await setEnabled(request, admin, installId, true);
      }
      const back = await settle(() => fetchAnonymous(request, url), (read) => read.status === 200);
      expect(back.status, 'enabled again').toBe(200);
    });

    test('a resource token calls tools as the user', async ({ request, playwright }) => {
      const tokens = await resourceToken(playwright, request, admin, endpoint(admin));
      clients.push(tokens.clientId);
      const agent: Client = { label: 'tenant A admin through a URL client', base: admin.base, token: tokens.access };
      const tools = await toolsOf(request, agent);
      expect(tools.map((tool) => tool.name)).toEqual(expect.arrayContaining(TOOLS));
      expect(collectionEnum(tools, 'create_record')).toContain(sc().name);
      const id = await createThrough(request, agent, 'mcp-oauth');
      const me = await call(request, admin, 'GET', '/api/me');
      expect(me.status, show(me)).toBe(200);
      const userId = resourceOf(me).id;
      const record = await call(request, admin, 'GET', `/api/${sc().name}/${id}`);
      expect(resourceOf(record).relationships?.createdBy?.data).toEqual({ type: 'users', id: userId });
      const history = await call(request, admin, 'GET', `/api/${sc().name}/${id}/_history`);
      expect(history.status, show(history)).toBe(200);
      const versions = resourcesOf(history);
      expect(versions.length).toBeGreaterThan(0);
      expect(versions[0].relationships?.changedBy?.data).toEqual({ type: 'users', id: userId });
      const via = versions[0].relationships?.changedVia?.data;
      expect(isRecord(via) && via.type, 'changed via kn-mcp').toBe('users');
      expect(isRecord(via) && via.id, "kn-mcp's principal, not the user").not.toBe(userId);
      const same = await createThrough(request, admin, 'mcp-oauth-pat-path');
      const viaSession = resourcesOf(await call(request, admin, 'GET', `/api/${sc().name}/${same}/_history`))[0]?.relationships?.changedVia?.data;
      expect(viaSession, 'the same principal as a session token reaches kn-mcp through').toEqual(via);
    });
  });
});
