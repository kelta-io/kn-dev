// Spec p5/15: kn-mcp's configuration and package tools: the config types and items, plan and apply
// through spec p2/31's engine (the items form of spec p5/20), export, seed records and the
// configuration docs, always as the caller through the delegated token. Kelta Next only; every
// case skips until the stack has built p5/15 (support/slices.ts). The install is upgraded to the
// newest kn-mcp version first (spec C1: the setup grants are a consent widening).
import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, isRecord, member, need, resourceOf, show, tenantB, uniqueName, type Client } from '../support/api';
import {
  callTool,
  documentOf,
  dropScratch,
  ensureLatest,
  expectToolError,
  installApply,
  onAdmin,
  resultOf,
  rpc,
  rpcErrorOf,
  send,
  scratchCollection,
  toolsOf,
  type Scratch,
  type Tool,
  type ToolResult,
} from '../support/mcp';
import { dropParent, grant, parentRecord } from '../support/files';
import { forSlice } from '../support/slices';
import { packagePrefix, packagePrefixes } from '../../support/package-prefix';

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

/**
 * The `enum` at `pointer` of `tool`'s input schema, or []. `pointer` is the JSON Pointer's segments
 * with every schema keyword spelled out (`['properties', 'items', 'items', 'properties', 'configType']`
 * is `/properties/items/items/properties/configType`), so a property named `items` is never read as
 * the `items` keyword.
 */
function enumAt(tools: readonly Tool[], name: string, pointer: readonly string[]): string[] {
  let node: unknown = tools.find((tool) => tool.name === name)?.inputSchema;
  for (const segment of pointer) {
    if (!isRecord(node)) return [];
    node = node[segment];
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

/** The plan's `unwritable` entries (spec C8: `{type, key, reason}`). */
function unwritableOf(attributes: Record<string, unknown>): Record<string, unknown>[] {
  return Array.isArray(attributes.unwritable) ? attributes.unwritable.filter(isRecord) : [];
}

/** The served `config-types` rows of `list_config_types` (spec C3, C6). */
function typeRows(result: ToolResult): Record<string, unknown>[] {
  const document = documentOf(result);
  return Array.isArray(document.data) ? document.data.filter(isRecord) : [];
}

function attributesOf(row: Record<string, unknown>): Record<string, unknown> {
  return isRecord(row.attributes) ? row.attributes : {};
}

/** The one `config-items` resource of `get_config_item` (spec C3: served unchanged). */
function itemOf(result: ToolResult): Record<string, unknown> {
  const document = documentOf(result);
  expect(isRecord(document.data) && document.data.type === 'config-items', JSON.stringify(document)).toBe(true);
  return attributesOf(document.data as Record<string, unknown>);
}

test.describe('P5.15 kn-mcp configuration tools', forSlice('p5/15'), () => {
  test.describe.configure({ mode: 'serial' });

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
  });

  async function plan(request: APIRequestContext, args: Record<string, unknown>, client: Client = admin): Promise<Record<string, unknown>> {
    return planAttributes(await callTool(request, onAdmin(client), 'plan_config', args));
  }

  async function apply(request: APIRequestContext, args: Record<string, unknown>, planned: Record<string, unknown>, allowDestructive = false): Promise<ToolResult> {
    return callTool(request, onAdmin(admin), 'apply_config', {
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

  test("the upgrade's consent lists the three delegated setup grants", async ({ request }) => {
    const applied = await installApply(request, admin, null);
    const delegated = (applied.delegatedGrants ?? {}) as { system?: unknown; readOnlySystem?: unknown };
    const system = Array.isArray(delegated.system) ? delegated.system : [];
    for (const grant of ['VIEW_SETUP', 'CUSTOMIZE_APPLICATION', 'MANAGE_WORKFLOWS']) expect(system, grant).toContain(grant);
    // MANAGE_USERS is consented only as a read (spec p8/06 R3: `readOnlySystem`), never to use.
    for (const refused of ['MODIFY_ALL_DATA', 'MANAGE_USERS', 'MANAGE_LISTVIEWS']) expect(system, refused).not.toContain(refused);
    expect(delegated.readOnlySystem).toContain('MANAGE_USERS');
    const consent = JSON.stringify(applied);
    for (const refused of ['MODIFY_ALL_DATA', 'MANAGE_LISTVIEWS']) expect(consent, refused).not.toContain(refused);
  });

  test("an admin lists the eight config tools whose type enums name the tenant's types", async ({ request }) => {
    // seed_records is listed only while a user collection takes creates (C12): this case makes its
    // own, so it does not lean on what another suite left behind.
    const scratch = await scratchCollection(request, admin, uniqueName('acc_mcp_list'), ['name']);
    try {
      await listsConfigTools(request);
    } finally {
      await dropScratch(request, admin, scratch);
    }
  });

  async function listsConfigTools(request: APIRequestContext): Promise<void> {
    let tools = await toolsOf(request, onAdmin(admin));
    await expect.poll(async () => {
      tools = await toolsOf(request, onAdmin(admin));
      return tools.map((tool) => tool.name);
    }, { message: 'the config tools' }).toEqual(expect.arrayContaining(CONFIG_TOOLS));
    for (const type of ['collections', 'fields', 'global-picklists', 'validation-rules', 'ui-views', 'list-views', 'ui-menus', 'flows']) {
      expect(enumAt(tools, 'describe_config_type', ['properties', 'type']), type).toContain(type);
      expect(enumAt(tools, 'plan_config', ['properties', 'items', 'items', 'properties', 'configType']), type).toContain(type);
      expect(enumAt(tools, 'plan_config', ['properties', 'deletes', 'items', 'properties', 'type']), type).toContain(type);
    }
    const byName = new Map(tools.map((tool) => [tool.name, tool]));
    expect(byName.get('plan_config')?.annotations?.readOnlyHint).toBe(true);
    expect(byName.get('apply_config')?.annotations?.destructiveHint).toBe(true);
    expect(byName.get('apply_config')?.annotations?.idempotentHint).toBe(false);
    expect(byName.get('seed_records')?.annotations?.destructiveHint).toBe(false);
  }

  test.describe('as a Standard User', () => {
    test('a member without VIEW_SETUP lists no config tool', async ({ request }) => {
      const reader = need(member, 'MEMBER_TOKEN is required');
      // list_records is listed only while the caller reads a user collection (spec p5/14 C12): the
      // case grants its own, so it does not lean on what another suite left behind.
      const parent = await parentRecord(request);
      try {
        await grant(request, parent, reader, { canRead: true });
        let names: string[] = [];
        await expect
          .poll(async () => {
            names = (await toolsOf(request, reader)).map((tool) => tool.name);
            return names;
          }, { message: "the member's data tools" })
          .toContain('list_records');
        for (const name of CONFIG_TOOLS) expect(names, name).not.toContain(name);
        // Spec p8/41 R14, R25: they are the admin address's, which a member may not open.
        const refused = await send(request, onAdmin(reader), JSON.stringify({ jsonrpc: '2.0', id: 1, method: 'tools/list' }));
        expect(refused.status, refused.text).toBe(403);
      } finally {
        await dropParent(request, parent);
      }
    });
  });

  test('a type the caller cannot write is in no write enum, and one it cannot read is in no read enum', async ({ request }) => {
    const rows = typeRows(await callTool(request, onAdmin(admin), 'list_config_types', {}));
    const tools = await toolsOf(request, onAdmin(admin));
    const writeEnum = enumAt(tools, 'plan_config', ['properties', 'items', 'items', 'properties', 'configType']);
    const readEnum = enumAt(tools, 'list_config_items', ['properties', 'type']);
    expect(writeEnum.length, 'the write enum is not empty').toBeGreaterThan(0);
    for (const row of rows) {
      const name = String(row.id);
      const attributes = attributesOf(row);
      expect(writeEnum.includes(name), `${name} writable`).toBe(attributes.writable === true);
      expect(readEnum.includes(name), `${name} readable`).toBe(attributes.readable === true);
      if (attributes.readOnly === true) expect(attributes.writable, `${name} is read-only`).toBe(false);
    }
    // Spec C6, C7 with spec p8/06 R3, R4: the grant rows are readable through the read-only
    // MANAGE_USERS on the meet, never writable; tenant settings are unwritable.
    const byName = new Map(rows.map((row) => [String(row.id), attributesOf(row)]));
    expect(byName.get('profile-system-permissions')?.readable).toBe(true);
    expect(byName.get('profile-system-permissions')?.writable).toBe(false);
    expect(byName.get('setting-values')?.writable).toBe(false);
  });

  test('the grant rows are readable through kn-mcp and never writable', async ({ request }) => {
    // Spec p8/06 R3, R4: kn-mcp's read-only MANAGE_USERS meets profile-system-permissions'
    // readPermission for a read; its writePermission (MANAGE_USERS, MODIFY_ALL_DATA) stays out of reach.
    const result = await callTool(request, onAdmin(admin), 'list_config_items', { type: 'profile-system-permissions', page: { size: 20 } });
    expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
    expect(JSON.stringify(result.structuredContent)).toContain('permissionName');
    const tools = await toolsOf(request, onAdmin(admin));
    const writeEnum = enumAt(tools, 'plan_config', ['properties', 'items', 'items', 'properties', 'configType']);
    expect(writeEnum).not.toContain('profile-system-permissions');
  });

  test('list_config_types and describe_config_type answer the types and a schema', async ({ request }) => {
    const rows = typeRows(await callTool(request, onAdmin(admin), 'list_config_types', {}));
    expect(rows.map((row) => String(row.id))).toEqual(expect.arrayContaining(['collections', 'fields', 'flows', 'ui-views']));
    const fields = attributesOf(rows.find((row) => row.id === 'fields') ?? {});
    expect(fields.naturalKeySeparator, 'the served document, separator included').toBe('.');
    const described = documentOf(await callTool(request, onAdmin(admin), 'describe_config_type', { type: 'global-picklists' }));
    const attributes = isRecord(described.data) && isRecord(described.data.attributes) ? described.data.attributes : {};
    expect(isRecord(attributes.schema), JSON.stringify(described)).toBe(true);
  });

  test('list_config_items and get_config_item read an item by natural key, and a missing key is CONFIG_ITEM_NOT_FOUND', async ({ request }) => {
    const name = uniqueName('acc_mcp_pl');
    try {
      await write(request, [picklist(name, { description: 'read me' })]);
      const listed = documentOf(await callTool(request, onAdmin(admin), 'list_config_items', { type: 'global-picklists', key: name }));
      expect(JSON.stringify(listed)).toContain(name);
      const got = itemOf(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'global-picklists', key: name }));
      expect(got).toMatchObject({ configType: 'global-picklists', key: name });
      expect(got.content).toMatchObject({ name, description: 'read me' });
      expectToolError(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'global-picklists', key: `${name}_missing` }), 404, 'CONFIG_ITEM_NOT_FOUND');
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  // -------------------------------------------------------------------------------------------
  // Plan and apply (C4, C5)
  // -------------------------------------------------------------------------------------------

  test('plan_config of a collection, a field and a picklist writes nothing, and apply_config of its digest creates them via kn-mcp', async ({ request }) => {
    const collection = uniqueName('acc_mcp_c');
    const pl = uniqueName('acc_mcp_pl');
    const idPrefix = packagePrefix(await packagePrefixes(request, admin, call, [collection]), collection);
    const items: Entry[] = [
      { configType: 'collections', content: { name: collection, displayName: `Acc ${collection}`, idPrefix } },
      { configType: 'fields', content: { collectionId: collection, name: 'title', displayName: 'Title', fieldType: 'TEXT' } },
      picklist(pl),
    ];
    try {
      const planned = await plan(request, { items });
      expect(planned.empty).toBe(false);
      const actions = stepsOf(planned).map((step) => `${step.action} ${step.type}`);
      expect(actions).toEqual(expect.arrayContaining(['create collections', 'create fields', 'create global-picklists']));
      expectToolError(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'global-picklists', key: pl }), 404, 'CONFIG_ITEM_NOT_FOUND');
      const applied = documentOf(await apply(request, { items }, planned));
      // Spec C9 (c): the config-applies row names the install as `via`.
      const applyData = isRecord(applied.data) ? applied.data : {};
      const via = isRecord(applyData.relationships) && isRecord(applyData.relationships.actorVia) ? applyData.relationships.actorVia.data : null;
      expect(isRecord(via), JSON.stringify(applied)).toBe(true);
      documentOf(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'collections', key: collection }));
      documentOf(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'fields', key: `${collection}.title` }));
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
      const got = itemOf(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'global-picklists', key: name }));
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
      expectToolError(await callTool(request, onAdmin(admin), 'apply_config', { items }), 400, 'INVALID_ARGUMENT');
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
      expect(unwritableOf(planned), JSON.stringify(planned)).toHaveLength(0);
      documentOf(await apply(request, { items }, planned));
      const keys: Ref[] = [
        { type: 'validation-rules', key: `${scratch.name}:${rule}` },
        { type: 'list-views', key: `${scratch.name}:${listView}` },
        { type: 'ui-menus', key: menu },
        { type: 'ui-views', key: view },
      ];
      for (const ref of keys) documentOf(await callTool(request, onAdmin(admin), 'get_config_item', { type: ref.type, key: ref.key }));
    } finally {
      await remove(request, [
        { type: 'ui-views', key: view },
        { type: 'ui-menus', key: menu },
      ]);
      await dropScratch(request, admin, scratch);
    }
  });

  test('a flow applies inactive, and a flow planned active is unwritable', async ({ request }) => {
    // A flow's name is `^[a-z][a-z0-9-]{0,62}$`: hyphens, never the underscores uniqueName joins with.
    const name = uniqueName('acc_mcp_flow').replaceAll('_', '-');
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
      expect(unwritableOf(activePlan), JSON.stringify(activePlan)).toEqual([{ type: 'flows', key: name, reason: 'activation-needs-session' }]);
      expectToolError(await apply(request, { items: [flow(true)] }, activePlan), 422, 'ITEM_NOT_WRITABLE');
      const draft = await plan(request, { items: [flow(false)] });
      documentOf(await apply(request, { items: [flow(false)] }, draft));
      const got = itemOf(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'flows', key: name }));
      expect((got.content as Record<string, unknown>).active).toBe(false);
    } finally {
      await remove(request, [{ type: 'flows', key: name }]);
    }
  });

  test("the engine's refusals reach the agent with their pointers", async ({ request }) => {
    const both = await callTool(request, onAdmin(admin), 'plan_config', { items: [picklist(uniqueName('acc_mcp_pl'))], files: [], mode: 'merge' });
    expectToolError(both, 400);
    expectToolError(await callTool(request, onAdmin(admin), 'plan_config', { items: [], deletes: [] }), 422, 'TREE_EMPTY');
    const bad = expectToolError(
      await callTool(request, onAdmin(admin), 'plan_config', { items: [{ configType: 'global-picklists', content: { values: 'not-an-array' } }] }),
      422,
    );
    expect(JSON.stringify(bad)).toContain('/data/attributes/items/0');
    expectToolError(await callTool(request, onAdmin(admin), 'plan_config', { items: [{ configType: 'no-such-type', content: {} }] }), 400, 'INVALID_ARGUMENT');
  });

  // -------------------------------------------------------------------------------------------
  // The delegated engine (C6–C11)
  // -------------------------------------------------------------------------------------------

  test('a tenant setting is unwritable for the agent', async ({ request }) => {
    const listed = documentOf(await callTool(request, onAdmin(admin), 'list_config_items', { type: 'setting-values', page: { size: 1 } }));
    const rows = Array.isArray(listed.data) ? listed.data.filter(isRecord) : [];
    // A tenant with no value of its own (a fresh stack) still has the case: kn-mcp refuses the type
    // before it reads the content, so a value it could hold serves as well as a stored one.
    const content = rows.length > 0
      ? attributesOf(rows[0]).content as Record<string, unknown>
      : { key: 'config.apply.destructive-by-pat', scope: 'tenant', value: true };
    const entry: Entry = { configType: 'setting-values', content };
    // The tool's own enum leaves setting-values out (spec C6), so the request goes to the platform.
    expectToolError(await callTool(request, onAdmin(admin), 'plan_config', { items: [entry] }), 400, 'INVALID_ARGUMENT');
  });

  test('a type the consent does not open is unwritable before consent', async ({ request }) => {
    // auth-methods: readable with VIEW_SETUP, written only with MANAGE_USERS, which kn-mcp never asks for.
    const listed = documentOf(await callTool(request, onAdmin(admin), 'list_config_items', { type: 'auth-methods', page: { size: 1 } }));
    const rows = Array.isArray(listed.data) ? listed.data.filter(isRecord) : [];
    test.skip(rows.length === 0, 'the tenant has no auth-methods item');
    // A write of the item as it is: the first row is the seeded `password` method, which is not the
    // tenant's own, so a delete would be ITEM_NOT_WRITABLE ("reset it instead") whoever plans it.
    const entry: Entry = { configType: 'auth-methods', content: attributesOf(rows[0]).content as Record<string, unknown> };
    const args = { items: [entry] };
    // The write enum leaves auth-methods out; the platform's plan is the proof, so plan with the admin's session too.
    expectToolError(await callTool(request, onAdmin(admin), 'plan_config', args), 400, 'INVALID_ARGUMENT');
    const sessionPlan = await call(request, admin, 'POST', '/api/admin/config/plans', { data: { type: 'config-plans', attributes: args } });
    expect(sessionPlan.status, show(sessionPlan)).toBe(200);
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
      expect(String((approval as Record<string, unknown>).command)).toContain(`kelta approve --digest ${String(planned.digest)} -f `);
      // What `kelta approve` sends, on the admin's signed-in session (spec C14).
      const approved = await call(request, admin, 'POST', '/api/admin/config/approvals', {
        data: { type: 'config-approvals', attributes: { ...args, planDigest: planned.digest } },
      });
      expect(approved.status, show(approved)).toBe(201);
      documentOf(await apply(request, args, planned, true));
      expectToolError(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'global-picklists', key: name }), 404, 'CONFIG_ITEM_NOT_FOUND');
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  test('an access step needs an approval', async ({ request }) => {
    let scratch: Scratch | null = null;
    try {
      scratch = await scratchCollection(request, admin, uniqueName('acc_mcp_acc'), ['title']);
      const got = itemOf(await callTool(request, onAdmin(admin), 'get_config_item', { type: 'collections', key: scratch.name }));
      const content = { ...(got.content as Record<string, unknown>), ownerField: 'createdBy', ownerScope: 'ALL' };
      const args = { items: [{ configType: 'collections', content }] };
      const planned = await plan(request, args);
      expect(planned.destructive, JSON.stringify(planned)).toBe(true);
      expectToolError(await apply(request, args, planned, true), 403, 'DESTRUCTIVE_NEEDS_SESSION');
    } finally {
      await dropScratch(request, admin, scratch);
    }
  });

  test("another tenant's item is not found through this tenant's endpoint", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are required');
    await ensureLatest(request, other);
    const name = uniqueName('acc_mcp_pl');
    try {
      await write(request, [picklist(name)]);
      expectToolError(await callTool(request, onAdmin(other), 'get_config_item', { type: 'global-picklists', key: name }), 404, 'CONFIG_ITEM_NOT_FOUND');
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  // -------------------------------------------------------------------------------------------
  // Package tools (C3, C12)
  // -------------------------------------------------------------------------------------------

  test('export_config answers a selection, and its files plan empty', async ({ request }) => {
    const name = uniqueName('acc_mcp_pl');
    try {
      await write(request, [picklist(name)]);
      const exported = documentOf(
        await callTool(request, onAdmin(admin), 'export_config', { roots: [{ type: 'global-picklists', key: name }], closure: 'exact' }),
      );
      const attributes = isRecord(exported.data) && isRecord(exported.data.attributes) ? exported.data.attributes : {};
      expect(Array.isArray(attributes.files), JSON.stringify(exported)).toBe(true);
      expect(JSON.stringify(attributes.files)).toContain(name);
      // An exported file also carries `bytes` and `sha256`; a plan takes a tree file, `{path, content}`.
      const files = (attributes.files as { path: string; content: string }[]).map(({ path, content }) => ({ path, content }));
      const again = await plan(request, { files });
      expect(again.empty, JSON.stringify(again)).toBe(true);
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  test.describe('seed records', () => {
    let parent: Scratch | null = null;
    let child: Scratch | null = null;

    test.beforeAll(async ({ request }) => {
      parent = await scratchCollection(request, admin, uniqueName('acc_mcp_acct'), ['name'], false, { canRead: true, canCreate: true });
      child = await scratchCollection(request, admin, uniqueName('acc_mcp_cont'), ['email'], false, { canRead: true, canCreate: true });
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
        await callTool(request, onAdmin(admin), 'seed_records', {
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
        await callTool(request, onAdmin(admin), 'seed_records', {
          collection: c.name,
          records: [{ email: 'c@example.com', account: 'Northwind' }, { email: 'd@example.com', account: 'Nobody' }],
          references: { account: `${p.name}.name` },
        }),
        422,
        'SEED_REFERENCE_UNRESOLVED',
      );
      expect(JSON.stringify(unresolved)).toContain('/records/1/account');
      const after = await call(request, admin, 'GET', `/api/${c.name}?page[size]=1000`);
      expect(Array.isArray(after.body.data) ? after.body.data.length : -1, 'nothing written').toBe(count);
      const failing = await callTool(request, onAdmin(admin), 'seed_records', {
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
  // Resources (C15)
  // -------------------------------------------------------------------------------------------

  test("the configuration docs are resources, and a config type resource is the caller's", async ({ request }) => {
    const listed = resultOf(await rpc(request, onAdmin(admin), 'resources/list'));
    const uris = (Array.isArray(listed.resources) ? listed.resources.filter(isRecord) : []).map((resource) => String(resource.uri));
    for (const topic of ['configuration', 'views', 'list-views', 'menus', 'flows', 'packages']) expect(uris).toContain(`kn://docs/${topic}`);
    const templates = resultOf(await rpc(request, onAdmin(admin), 'resources/templates/list'));
    expect(JSON.stringify(templates)).toContain('kn://config-types/{type}');
    const read = resultOf(await rpc(request, onAdmin(admin), 'resources/read', { uri: 'kn://config-types/global-picklists' }));
    expect(JSON.stringify(read)).toContain('schema');
    const unknown = await rpc(request, onAdmin(admin), 'resources/read', { uri: 'kn://config-types/no-such-type' });
    expect(rpcErrorOf(unknown).code).toBe(-32002);
    const reader = member;
    if (reader !== null) {
      const hidden = await rpc(request, reader, 'resources/read', { uri: 'kn://config-types/global-picklists' });
      expect(rpcErrorOf(hidden).code, 'a member without VIEW_SETUP reads no config type').toBe(-32002);
    }
  });
});

// Spec p8/09 R5: a metric's write check runs in the plan, so `plan_config` shows it before any
// apply. Skips until the stack has built p8/09.
test.describe('P8.09 metrics through the config tools', forSlice('p8/09'), () => {
  let scratch: Scratch | null = null;

  test.beforeAll(async ({ request }) => {
    await ensureLatest(request, admin);
    scratch = await scratchCollection(request, admin, uniqueName('acc_mcp_metrics'), ['title']);
  });

  test.afterAll(async ({ request }) => {
    await dropScratch(request, admin, scratch);
  });

  test('plan_config shows METRIC_INVALID with pointers before apply', async ({ request }) => {
    expect(scratch).not.toBeNull();
    const name = uniqueName('acc-mcp-metric').replace(/_/g, '-');
    // A sum of a text field and an unknown preset: two problems, each with its pointer into the item.
    const items: Entry[] = [{
      configType: 'metrics',
      content: {
        name,
        displayName: 'Acceptance metric',
        collection: (scratch as Scratch).name,
        measure: { kind: 'sum', field: 'title' },
        timeField: 'createdAt',
        defaultRange: 'fortnight',
        dimensions: [],
      },
    }];
    const refused = await callTool(request, onAdmin(admin), 'plan_config', { items });
    const error = expectToolError(refused, 422, 'METRIC_INVALID');
    const errors = Array.isArray(refused.structuredContent.errors) ? refused.structuredContent.errors.filter(isRecord) : [];
    const pointers = errors
      .filter((entry) => entry.code === 'METRIC_INVALID')
      .map((entry) => (isRecord(entry.source) ? String(entry.source.pointer ?? '') : ''));
    expect(pointers.length, JSON.stringify(error)).toBeGreaterThanOrEqual(2);
    for (const pointer of pointers) expect(pointer, JSON.stringify(refused.structuredContent)).toMatch(/^\/data\/attributes\/items\/0\//);
    expect(pointers.some((pointer) => pointer.includes('measure'))).toBe(true);
    expect(pointers.some((pointer) => pointer.includes('defaultRange'))).toBe(true);
    // The plan wrote nothing.
    const found = await call(request, admin, 'GET', `/api/admin/config/types/metrics/items?filter[key]=${encodeURIComponent(name)}`);
    expect(found.status, show(found)).toBe(200);
    expect(Array.isArray(found.body.data) ? found.body.data : [], show(found)).toEqual([]);
  });
});
