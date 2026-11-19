// Spec p5/15: kn-mcp's configuration and package tools: the config types and items, plan and apply
// through spec p2/31's engine (the items form of spec p5/20), export, seed records and the
// configuration docs, always as the caller through the delegated token. Kelta Next only; every
// case skips until the stack has built p5/15 (support/slices.ts). The install is upgraded to the
// newest kn-mcp version first (spec C1: the setup grants are a consent widening).
import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, isRecord, member, need, resourceOf, show, uniqueName, type Client } from '../support/api';
import {
  callTool,
  documentOf,
  dropScratch,
  ensureLatest,
  expectToolError,
  resultOf,
  rpc,
  rpcErrorOf,
  scratchCollection,
  toolsOf,
  type Scratch,
  type Tool,
  type ToolResult,
} from '../support/mcp';
import { forSlice } from '../support/slices';

const CONFIG_TOOLS = [
  'apply_config',
  'describe_config_type',
  'export_config',
  'get_config_item',
  'list_config_items',
  'list_config_types',
  'plan_config',
  'seed_records',
].sort();

interface Entry {
  readonly configType: string;
  readonly content: Record<string, unknown>;
}

interface Ref {
  readonly type: string;
  readonly key: string;
}

function picklist(name: string, extra: Record<string, unknown> = {}): Entry {
  return { configType: 'global-picklists', content: { name, values: [{ value: 'low' }, { value: 'high' }], ...extra } };
}

/** The `enum` at `path` (property names, `items` for an array's items) of `tool`'s input schema, or []. */
function enumAt(tools: readonly Tool[], name: string, path: readonly string[]): string[] {
  let node: unknown = tools.find((tool) => tool.name === name)?.inputSchema;
  for (const step of path) {
    if (!isRecord(node)) return [];
    node = step === 'items' ? node.items : isRecord(node.properties) ? node.properties[step] : undefined;
  }
  return isRecord(node) && Array.isArray(node.enum) ? node.enum.map(String) : [];
}

/** The plan document's attributes of a successful `plan_config`. */
function planAttributes(result: ToolResult): Record<string, unknown> {
  const document = documentOf(result);
  const data = document.data;
  expect(isRecord(data) && isRecord(data.attributes), JSON.stringify(document)).toBe(true);
  return (data as { attributes: Record<string, unknown> }).attributes;
}

function stepsOf(attributes: Record<string, unknown>): Record<string, unknown>[] {
  return Array.isArray(attributes.steps) ? attributes.steps.filter(isRecord) : [];
}

test.describe('P5.15 kn-mcp configuration tools', forSlice('p5/15'), () => {
  test.describe.configure({ mode: 'serial' });

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
  });

  async function plan(request: APIRequestContext, args: Record<string, unknown>, client: Client = admin): Promise<Record<string, unknown>> {
    return planAttributes(await callTool(request, client, 'plan_config', args));
  }

  async function apply(request: APIRequestContext, args: Record<string, unknown>, planned: Record<string, unknown>, allowDestructive = false): Promise<ToolResult> {
    return callTool(request, admin, 'apply_config', {
      ...args,
      planDigest: planned.digest,
      touchesAdministrators: planned.touchesAdministrators === true,
      allowDestructive,
    });
  }

  /** Plans and applies through kn-mcp; asserts the apply wrote. */
  async function write(request: APIRequestContext, items: readonly Entry[]): Promise<void> {
    const planned = await plan(request, { items });
    documentOf(await apply(request, { items }, planned));
  }

  /** Removes items with the admin's own session (a person's delete needs no approval); a missing item is fine. */
  async function remove(request: APIRequestContext, refs: readonly Ref[]): Promise<void> {
    const present: Ref[] = [];
    for (const ref of refs) {
      const found = await call(request, admin, 'GET', `/api/admin/config/types/${ref.type}/items?filter[key]=${encodeURIComponent(ref.key)}`);
      if (found.status === 200 && Array.isArray(found.body.data) && found.body.data.length > 0) present.push(ref);
    }
    if (present.length === 0) return;
    const planned = await call(request, admin, 'POST', '/api/admin/config/plans', { data: { type: 'config-plans', attributes: { items: [], deletes: present } } });
    if (planned.status !== 200) return;
    const attributes = resourceOf(planned).attributes;
    await call(request, admin, 'POST', '/api/admin/config/applies', {
      data: {
        type: 'config-applies',
        attributes: { items: [], deletes: present, planDigest: attributes.digest, touchesAdministrators: attributes.touchesAdministrators === true, allowDestructive: true },
      },
    });
  }

  // -------------------------------------------------------------------------------------------
  // The catalog (C2, C3)
  // -------------------------------------------------------------------------------------------

  test("an admin lists the eight config tools whose type enums name the tenant's types", async ({ request }) => {
    const tools = await toolsOf(request, admin);
    const names = tools.map((tool) => tool.name);
    expect(names).toEqual(expect.arrayContaining(CONFIG_TOOLS));
    for (const type of ['collections', 'fields', 'global-picklists', 'validation-rules', 'ui-views', 'list-views', 'ui-menus', 'flows']) {
      expect(enumAt(tools, 'describe_config_type', ['type']), type).toContain(type);
      expect(enumAt(tools, 'plan_config', ['items', 'items', 'configType']), type).toContain(type);
      expect(enumAt(tools, 'plan_config', ['deletes', 'items', 'type']), type).toContain(type);
    }
    const byName = new Map(tools.map((tool) => [tool.name, tool]));
    expect(byName.get('plan_config')?.annotations?.readOnlyHint).toBe(true);
    expect(byName.get('apply_config')?.annotations?.destructiveHint).toBe(true);
    expect(byName.get('apply_config')?.annotations?.idempotentHint).toBe(false);
    expect(byName.get('seed_records')?.annotations?.destructiveHint).toBe(false);
  });

  test.describe('as a Standard User', () => {
    test('a member without VIEW_SETUP lists no config tool', async ({ request }) => {
      const reader = need(member, 'MEMBER_TOKEN is required');
      const names = (await toolsOf(request, reader)).map((tool) => tool.name);
      for (const name of CONFIG_TOOLS) expect(names, name).not.toContain(name);
      expect(names).toContain('list_records');
    });
  });

  test('a read-only type is in the read enums and in no write enum', async ({ request }) => {
    const types = documentOf(await callTool(request, admin, 'list_config_types', {}));
    const rows = Array.isArray(types.data) ? types.data.filter(isRecord) : [];
    const readOnly = rows.find((row) => isRecord(row.attributes) && row.attributes.readOnly === true);
    test.skip(readOnly === undefined, 'the tenant has no read-only config type');
    const name = String((readOnly as Record<string, unknown>).id);
    const tools = await toolsOf(request, admin);
    expect(enumAt(tools, 'list_config_items', ['type'])).toContain(name);
    expect(enumAt(tools, 'plan_config', ['items', 'items', 'configType'])).not.toContain(name);
    expect(enumAt(tools, 'apply_config', ['deletes', 'items', 'type'])).not.toContain(name);
  });

  test('list_config_types and describe_config_type answer the types and a schema', async ({ request }) => {
    const types = documentOf(await callTool(request, admin, 'list_config_types', {}));
    const ids = (Array.isArray(types.data) ? types.data.filter(isRecord) : []).map((row) => String(row.id));
    expect(ids).toEqual(expect.arrayContaining(['collections', 'fields', 'flows', 'ui-views']));
    const described = documentOf(await callTool(request, admin, 'describe_config_type', { type: 'global-picklists' }));
    const attributes = isRecord(described.data) && isRecord(described.data.attributes) ? described.data.attributes : {};
    expect(isRecord(attributes.schema), JSON.stringify(described)).toBe(true);
  });

  test('list_config_items and get_config_item read an item by natural key, and a missing key is CONFIG_ITEM_NOT_FOUND', async ({ request }) => {
    const name = uniqueName('acc_mcp_pl');
    try {
      await write(request, [picklist(name, { description: 'read me' })]);
      const listed = documentOf(await callTool(request, admin, 'list_config_items', { type: 'global-picklists', key: name }));
      expect(JSON.stringify(listed)).toContain(name);
      const got = documentOf(await callTool(request, admin, 'get_config_item', { type: 'global-picklists', key: name }));
      expect(got).toMatchObject({ type: 'global-picklists', key: name });
      expect(got.content).toMatchObject({ name, description: 'read me' });
      expectToolError(await callTool(request, admin, 'get_config_item', { type: 'global-picklists', key: `${name}_missing` }), 404, 'CONFIG_ITEM_NOT_FOUND');
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  // -------------------------------------------------------------------------------------------
  // Plan and apply (C4, C5)
  // -------------------------------------------------------------------------------------------

  test('plan_config of a collection, a field and a picklist writes nothing, and apply_config of its digest creates them', async ({ request }) => {
    const collection = uniqueName('acc_mcp_c');
    const pl = uniqueName('acc_mcp_pl');
    const items: Entry[] = [
      { configType: 'collections', content: { name: collection, displayName: `Acc ${collection}` } },
      { configType: 'fields', content: { collectionId: collection, name: 'title', displayName: 'Title', fieldType: 'TEXT' } },
      picklist(pl),
    ];
    try {
      const planned = await plan(request, { items });
      expect(planned.empty).toBe(false);
      const actions = stepsOf(planned).map((step) => `${step.action} ${step.type}`);
      expect(actions).toEqual(expect.arrayContaining(['create collections', 'create fields', 'create global-picklists']));
      expectToolError(await callTool(request, admin, 'get_config_item', { type: 'global-picklists', key: pl }), 404, 'CONFIG_ITEM_NOT_FOUND');
      documentOf(await apply(request, { items }, planned));
      documentOf(await callTool(request, admin, 'get_config_item', { type: 'collections', key: collection }));
      documentOf(await callTool(request, admin, 'get_config_item', { type: 'fields', key: `${collection}.title` }));
      expect((await plan(request, { items })).empty, 'the same request plans nothing').toBe(true);
    } finally {
      await remove(request, [
        { type: 'global-picklists', key: pl },
        { type: 'collections', key: collection },
      ]);
    }
  });

  test('get then plan of the same item is an empty plan', async ({ request }) => {
    const name = uniqueName('acc_mcp_pl');
    try {
      await write(request, [picklist(name, { description: 'round trip' })]);
      const got = documentOf(await callTool(request, admin, 'get_config_item', { type: 'global-picklists', key: name }));
      const again = await plan(request, { items: [{ configType: 'global-picklists', content: got.content }] });
      expect(again.empty, JSON.stringify(again)).toBe(true);
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  test('apply_config without planDigest is a tool error and a stale digest is PLAN_STALE', async ({ request }) => {
    const name = uniqueName('acc_mcp_pl');
    try {
      const items = [picklist(name)];
      expectToolError(await callTool(request, admin, 'apply_config', { items }), 400, 'INVALID_ARGUMENT');
      const planned = await plan(request, { items });
      documentOf(await apply(request, { items }, planned));
      expectToolError(await apply(request, { items }, planned), 409, 'PLAN_STALE');
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  test('a validation rule, a list view, a menu and a view apply in one plan', async ({ request }) => {
    let scratch: Scratch | null = null;
    const rule = uniqueName('acc_mcp_rule');
    const listView = uniqueName('acc-mcp-lv').replaceAll('_', '-');
    const menu = uniqueName('acc-mcp-menu').replaceAll('_', '-');
    const view = `acc.${uniqueName('mcp-view').replaceAll('_', '-')}`;
    try {
      scratch = await scratchCollection(request, admin, uniqueName('acc_mcp_ui'), ['title']);
      const items: Entry[] = [
        {
          configType: 'validation-rules',
          content: { collectionId: scratch.name, name: rule, errorConditionFormula: 'ISBLANK(title)', errorMessage: 'A title is required', errorField: 'title' },
        },
        { configType: 'list-views', content: { collectionId: scratch.name, name: listView, displayName: 'Acc list', columns: ['title'] } },
        { configType: 'ui-menus', content: { name: menu, displayName: 'Acc menu', items: [{ key: 'home', route: 'core.app.home' }] } },
        {
          configType: 'ui-views',
          content: {
            name: view,
            displayName: 'Acc view',
            published: false,
            definition: {
              schemaVersion: 1,
              state: {},
              sources: {},
              actions: {},
              nodes: [{ kind: 'component', id: 'heading', type: 'kn.page-header', componentVersion: '1.0.0', props: { title: 'Acc' }, slots: {}, events: {} }],
            },
          },
        },
      ];
      const planned = await plan(request, { items });
      const unwritable = Array.isArray(planned.unwritable) ? planned.unwritable : [];
      expect(unwritable, JSON.stringify(planned)).toHaveLength(0);
      documentOf(await apply(request, { items }, planned));
      const keys: Ref[] = [
        { type: 'validation-rules', key: `${scratch.name}:${rule}` },
        { type: 'list-views', key: `${scratch.name}:${listView}` },
        { type: 'ui-menus', key: menu },
        { type: 'ui-views', key: view },
      ];
      for (const ref of keys) documentOf(await callTool(request, admin, 'get_config_item', { type: ref.type, key: ref.key }));
    } finally {
      await remove(request, [
        { type: 'ui-views', key: view },
        { type: 'ui-menus', key: menu },
      ]);
      await dropScratch(request, admin, scratch);
    }
  });

  test('a flow applies inactive, and a flow planned active is unwritable', async ({ request }) => {
    const name = uniqueName('acc_mcp_flow');
    const flow = (active: boolean): Entry => ({
      configType: 'flows',
      content: {
        name,
        displayName: 'Acc flow',
        active,
        trigger: { type: 'manual' },
        definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } },
      },
    });
    try {
      const activePlan = await plan(request, { items: [flow(true)] });
      const unwritable = JSON.stringify(activePlan.unwritable ?? []);
      expect(unwritable, JSON.stringify(activePlan)).toContain(name);
      expect(unwritable).toContain('activation-needs-session');
      expectToolError(await apply(request, { items: [flow(true)] }, activePlan), 422, 'ITEM_NOT_WRITABLE');
      const draft = await plan(request, { items: [flow(false)] });
      documentOf(await apply(request, { items: [flow(false)] }, draft));
      const got = documentOf(await callTool(request, admin, 'get_config_item', { type: 'flows', key: name }));
      expect((got.content as Record<string, unknown>).active).toBe(false);
    } finally {
      await remove(request, [{ type: 'flows', key: name }]);
    }
  });

  test("the engine's refusals reach the agent with their pointers", async ({ request }) => {
    const both = await callTool(request, admin, 'plan_config', { items: [picklist(uniqueName('acc_mcp_pl'))], files: [], mode: 'merge' });
    expectToolError(both, 400);
    expectToolError(await callTool(request, admin, 'plan_config', { items: [], deletes: [] }), 422, 'TREE_EMPTY');
    const bad = expectToolError(
      await callTool(request, admin, 'plan_config', { items: [{ configType: 'global-picklists', content: { values: 'not-an-array' } }] }),
      422,
    );
    expect(JSON.stringify(bad)).toContain('/data/attributes/items/0');
    expectToolError(await callTool(request, admin, 'plan_config', { items: [{ configType: 'no-such-type', content: {} }] }), 400, 'INVALID_ARGUMENT');
  });

  // -------------------------------------------------------------------------------------------
  // The delegated engine (C6, C8)
  // -------------------------------------------------------------------------------------------

  test('a type the consent does not grant is unwritable', async ({ request }) => {
    const item: Entry = {
      configType: 'profile-system-permissions',
      content: { profileId: 'Standard User', permissionName: 'VIEW_SETUP' },
    };
    const result = await callTool(request, admin, 'plan_config', { items: [item] });
    if (result.isError) {
      // A type the delegation side cannot even read is refused at the plan.
      expect([403, 422]).toContain(result.structuredContent.status);
      return;
    }
    const planned = planAttributes(result);
    expect(JSON.stringify(planned.unwritable ?? []), JSON.stringify(planned)).toContain('permission');
    expectToolError(await apply(request, { items: [item] }, planned), 422, 'ITEM_NOT_WRITABLE');
  });

  test('a delete is DESTRUCTIVE_NEEDS_SESSION with the approve command, and applies after a session\'s approval', async ({ request }) => {
    const name = uniqueName('acc_mcp_pl');
    try {
      await write(request, [picklist(name)]);
      const args = { items: [], deletes: [{ type: 'global-picklists', key: name }] };
      const planned = await plan(request, args);
      expect(planned.destructive).toBe(true);
      const refused = await apply(request, args, planned, true);
      expectToolError(refused, 403, 'DESTRUCTIVE_NEEDS_SESSION');
      const approval = refused.structuredContent.approval;
      expect(isRecord(approval), JSON.stringify(refused.structuredContent)).toBe(true);
      expect((approval as Record<string, unknown>).digest).toBe(planned.digest);
      expect(String((approval as Record<string, unknown>).command)).toContain('kelta config approve --digest');
      // What `kelta config approve` sends, on the admin's signed-in session (spec C11).
      const approved = await call(request, admin, 'POST', '/api/admin/config/approvals', {
        data: { type: 'config-approvals', attributes: { ...args, planDigest: planned.digest } },
      });
      expect(approved.status, show(approved)).toBe(201);
      documentOf(await apply(request, args, planned, true));
      expectToolError(await callTool(request, admin, 'get_config_item', { type: 'global-picklists', key: name }), 404, 'CONFIG_ITEM_NOT_FOUND');
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  // -------------------------------------------------------------------------------------------
  // Package tools (C3, C9)
  // -------------------------------------------------------------------------------------------

  test('export_config answers a selection, and its files plan empty', async ({ request }) => {
    const name = uniqueName('acc_mcp_pl');
    try {
      await write(request, [picklist(name)]);
      const exported = documentOf(
        await callTool(request, admin, 'export_config', { roots: [{ type: 'global-picklists', key: name }], closure: 'exact' }),
      );
      const attributes = isRecord(exported.data) && isRecord(exported.data.attributes) ? exported.data.attributes : {};
      expect(Array.isArray(attributes.files), JSON.stringify(exported)).toBe(true);
      expect(JSON.stringify(attributes.files)).toContain(name);
      const again = await plan(request, { files: attributes.files });
      expect(again.empty, JSON.stringify(again)).toBe(true);
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  test.describe('seed records', () => {
    let parent: Scratch | null = null;
    let child: Scratch | null = null;

    test.beforeAll(async ({ request }) => {
      parent = await scratchCollection(request, admin, uniqueName('acc_mcp_acct'), ['name']);
      child = await scratchCollection(request, admin, uniqueName('acc_mcp_cont'), ['email']);
      const field = await call(request, admin, 'POST', '/api/fields', {
        data: {
          type: 'fields',
          attributes: { name: 'account', displayName: 'Account', fieldType: 'LOOKUP', referenceTarget: parent.name },
          relationships: { collectionId: { data: { type: 'collections', id: child.id } } },
        },
      });
      expect(field.status, show(field)).toBe(201);
      for (const name of ['Northwind', 'Contoso']) {
        const created = await call(request, admin, 'POST', `/api/${parent.name}`, { data: { type: parent.name, attributes: { name } } });
        expect(created.status, show(created)).toBe(201);
      }
    });

    test.afterAll(async ({ request }) => {
      await dropScratch(request, admin, child);
      await dropScratch(request, admin, parent);
    });

    test('seed_records resolves references by natural key and creates in order', async ({ request }) => {
      const [p, c] = [parent as Scratch, child as Scratch];
      const seeded = documentOf(
        await callTool(request, admin, 'seed_records', {
          collection: c.name,
          records: [
            { email: 'a@example.com', account: 'Northwind' },
            { email: 'b@example.com', account: 'Contoso' },
          ],
          references: { account: `${p.name}.name` },
        }),
      );
      const created = Array.isArray(seeded.created) ? seeded.created.filter(isRecord) : [];
      expect(created.map((entry) => entry.index)).toEqual([0, 1]);
      expect(seeded.failed ?? null).toBeNull();
      const listed = await call(request, admin, 'GET', `/api/${c.name}?include=account&sort=email`);
      expect(listed.status, show(listed)).toBe(200);
      expect(JSON.stringify(listed.body)).toContain('Northwind');
    });

    test('an unresolved reference writes nothing, and a failing record reports what was created', async ({ request }) => {
      const [p, c] = [parent as Scratch, child as Scratch];
      const before = await call(request, admin, 'GET', `/api/${c.name}?page[size]=1000`);
      const count = Array.isArray(before.body.data) ? before.body.data.length : 0;
      const unresolved = expectToolError(
        await callTool(request, admin, 'seed_records', {
          collection: c.name,
          records: [{ email: 'c@example.com', account: 'Northwind' }, { email: 'd@example.com', account: 'Nobody' }],
          references: { account: `${p.name}.name` },
        }),
        422,
        'REFERENCE_UNRESOLVED',
      );
      expect(JSON.stringify(unresolved)).toContain('/records/1/account');
      const after = await call(request, admin, 'GET', `/api/${c.name}?page[size]=1000`);
      expect(Array.isArray(after.body.data) ? after.body.data.length : -1, 'nothing written').toBe(count);
      const failing = await callTool(request, admin, 'seed_records', {
        collection: c.name,
        records: [{ email: 'e@example.com' }, { email: 'f@example.com', noSuchField: true }],
      });
      expect(failing.isError, JSON.stringify(failing.structuredContent)).toBe(true);
      const created = Array.isArray(failing.structuredContent.created) ? failing.structuredContent.created.filter(isRecord) : [];
      expect(created.map((entry) => entry.index)).toEqual([0]);
      expect(failing.structuredContent.failed).toMatchObject({ index: 1 });
    });
  });

  // -------------------------------------------------------------------------------------------
  // Resources (C12)
  // -------------------------------------------------------------------------------------------

  test("the configuration docs are resources, and a config type resource is the caller's", async ({ request }) => {
    const listed = resultOf(await rpc(request, admin, 'resources/list'));
    const uris = (Array.isArray(listed.resources) ? listed.resources.filter(isRecord) : []).map((resource) => String(resource.uri));
    for (const topic of ['configuration', 'views', 'list-views', 'menus', 'flows', 'packages']) expect(uris).toContain(`kn://docs/${topic}`);
    const templates = resultOf(await rpc(request, admin, 'resources/templates/list'));
    expect(JSON.stringify(templates)).toContain('kn://config-types/{type}');
    const read = resultOf(await rpc(request, admin, 'resources/read', { uri: 'kn://config-types/global-picklists' }));
    expect(JSON.stringify(read)).toContain('schema');
    const unknown = await rpc(request, admin, 'resources/read', { uri: 'kn://config-types/no-such-type' });
    expect(rpcErrorOf(unknown).code).toBe(-32002);
    const reader = member;
    if (reader !== null) {
      const hidden = await rpc(request, reader, 'resources/read', { uri: 'kn://config-types/global-picklists' });
      expect(rpcErrorOf(hidden).code, 'a member without VIEW_SETUP reads no config type').toBe(-32002);
    }
  });
});
