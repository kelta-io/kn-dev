// Spec p5/20 §6: the plan/apply engine's items form (C1–C4), which kelta's `config` commands and
// kn-mcp's configuration tools send. Kelta Next only; every case skips until the stack has built
// p5/20 (support/slices.ts).
import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, errorsOf, isRecord, member, need, pat, resourcesOf, show, whileBusy, type ApiResult, type Client } from '../support/api';
import { forSlice } from '../support/slices';

const PLANS = '/api/admin/config/plans';
const APPLIES = '/api/admin/config/applies';

interface Entry {
  readonly configType: string;
  readonly content: Record<string, unknown>;
}

interface Ref {
  readonly type: string;
  readonly key: string;
}

interface Step {
  readonly action: string;
  readonly type: string;
  readonly key: string;
  readonly destructive: boolean;
  readonly blocked: boolean;
  readonly cascade: Ref[];
}

interface Plan {
  readonly digest: string;
  readonly empty: boolean;
  readonly steps: Step[];
  readonly attributes: Record<string, unknown>;
}

let counter = 0;
function unique(prefix: string): string {
  counter += 1;
  return `${prefix}_${Date.now().toString(36)}${counter}`.toLowerCase();
}

function picklist(name: string, extra: Record<string, unknown> = {}): Entry {
  return { configType: 'global-picklists', content: { name, values: [{ value: 'low' }, { value: 'high' }], ...extra } };
}

async function planRaw(request: APIRequestContext, attributes: Record<string, unknown>, client: Client = admin): Promise<ApiResult> {
  return whileBusy(() => call(request, client, 'POST', PLANS, { data: { type: 'config-plans', attributes } }));
}

function planOf(result: ApiResult): Plan {
  expect(result.status, show(result)).toBe(200);
  const data = result.body.data;
  const attributes = isRecord(data) && isRecord(data.attributes) ? data.attributes : {};
  const steps = Array.isArray(attributes.steps) ? (attributes.steps.filter(isRecord) as unknown as Step[]) : [];
  return { digest: String(attributes.digest), empty: attributes.empty === true, steps, attributes };
}

async function plan(
  request: APIRequestContext,
  items: readonly Entry[],
  deletes: readonly Ref[] = [],
  client: Client = admin,
): Promise<Plan> {
  return planOf(await planRaw(request, { items, deletes }, client));
}

async function applyRaw(
  request: APIRequestContext,
  items: readonly Entry[],
  deletes: readonly Ref[],
  planned: Plan,
  allowDestructive: boolean,
  client: Client = admin,
): Promise<ApiResult> {
  return whileBusy(() => call(request, client, 'POST', APPLIES, {
    data: {
      type: 'config-applies',
      attributes: {
        items,
        deletes,
        planDigest: planned.digest,
        touchesAdministrators: planned.attributes.touchesAdministrators === true,
        allowDestructive,
      },
    },
  }));
}

/** Plans and applies; asserts the apply wrote. */
async function write(request: APIRequestContext, items: readonly Entry[], deletes: readonly Ref[] = []): Promise<Plan> {
  const planned = await plan(request, items, deletes);
  const applied = await applyRaw(request, items, deletes, planned, deletes.length > 0);
  expect(applied.status, show(applied)).toBe(201);
  return planned;
}

async function item(request: APIRequestContext, type: string, key: string): Promise<Record<string, unknown> | null> {
  const result = await whileBusy(() => call(request, admin, 'GET', `/api/admin/config/types/${type}/items?filter[key]=${encodeURIComponent(key)}`));
  expect(result.status, show(result)).toBe(200);
  const found = resourcesOf(result)[0];
  return found === undefined ? null : (found.attributes.content as Record<string, unknown>);
}

/** Removes what a case made; a missing item is fine. */
async function remove(request: APIRequestContext, refs: readonly Ref[]): Promise<void> {
  const present: Ref[] = [];
  for (const ref of refs) if ((await item(request, ref.type, ref.key)) !== null) present.push(ref);
  if (present.length === 0) return;
  await write(request, [], present);
}

function codes(result: ApiResult): string[] {
  return errorsOf(result).map((error) => String(error.code));
}

function pointers(result: ApiResult): string[] {
  return errorsOf(result).map((error) => String(error.source?.pointer ?? ''));
}

test.describe('P5.20 the plan/apply items form', forSlice('p5/20'), () => {
  test('an items plan derives the key and plans a create', async ({ request }) => {
    const name = unique('acc_items');
    const planned = await plan(request, [picklist(name)]);
    expect(planned.empty).toBe(false);
    expect(planned.steps).toHaveLength(1);
    expect(planned.steps[0]).toMatchObject({ action: 'create', type: 'global-picklists', key: name, destructive: false });
    expect(await item(request, 'global-picklists', name), 'a plan writes nothing').toBeNull();
  });

  test('an items apply creates, and the same request again plans nothing', async ({ request }) => {
    const name = unique('acc_items');
    try {
      await write(request, [picklist(name, { description: 'first' })]);
      expect(await item(request, 'global-picklists', name)).toMatchObject({ name, description: 'first' });
      const again = await plan(request, [picklist(name, { description: 'first' })]);
      expect(again.empty).toBe(true);
      expect(again.steps).toHaveLength(0);
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  test('an omitted attribute is cleared on update, as in a tree', async ({ request }) => {
    const name = unique('acc_items');
    try {
      await write(request, [picklist(name, { description: 'to be cleared' })]);
      const update = await plan(request, [picklist(name)]);
      expect(update.steps[0]).toMatchObject({ action: 'update', key: name });
      await write(request, [picklist(name)]);
      const stored = await item(request, 'global-picklists', name);
      expect(stored?.description ?? null).toBeNull();
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });

  test('a delete is a destructive step and needs allowDestructive', async ({ request }) => {
    const name = unique('acc_items');
    const ref = { type: 'global-picklists', key: name };
    try {
      await write(request, [picklist(name)]);
      const planned = await plan(request, [], [ref]);
      expect(planned.steps).toHaveLength(1);
      expect(planned.steps[0]).toMatchObject({ action: 'delete', type: 'global-picklists', key: name, destructive: true });
      const refused = await applyRaw(request, [], [ref], planned, false);
      expect(refused.status, show(refused)).toBe(409);
      expect(codes(refused)).toContain('DESTRUCTIVE_NOT_ALLOWED');
      expect(await item(request, 'global-picklists', name)).not.toBeNull();
      const applied = await applyRaw(request, [], [ref], planned, true);
      expect(applied.status, show(applied)).toBe(201);
      expect(await item(request, 'global-picklists', name)).toBeNull();
    } finally {
      await remove(request, [ref]);
    }
  });

  test("a delete the plan's other items still restrict is refused IN_USE", async ({ request }) => {
    const list = unique('acc_items');
    const collection = unique('acc_items_c');
    const made: Ref[] = [
      { type: 'collections', key: collection },
      { type: 'global-picklists', key: list },
    ];
    try {
      await write(request, [
        picklist(list),
        { configType: 'collections', content: { name: collection, displayName: collection } },
        {
          configType: 'fields',
          content: { collectionId: collection, name: 'status', fieldType: 'PICKLIST', displayName: 'status', picklist: { global: list } },
        },
      ]);
      const refused = await planRaw(request, { items: [], deletes: [{ type: 'global-picklists', key: list }] });
      expect(refused.status, show(refused)).toBe(409);
      expect(codes(refused)).toContain('IN_USE');
      expect(JSON.stringify(errorsOf(refused)[0]?.meta ?? {})).toContain(`${collection}.status`);
    } finally {
      await remove(request, made);
    }
  });

  test('a delete naming no item, or an item also written, is refused at its pointer', async ({ request }) => {
    const missing = await planRaw(request, { items: [], deletes: [{ type: 'global-picklists', key: unique('acc_absent') }] });
    expect(missing.status, show(missing)).toBe(422);
    expect(codes(missing)).toContain('TREE_INVALID');
    expect(pointers(missing)).toContain('/data/attributes/deletes/0');

    const name = unique('acc_items');
    const both = await planRaw(request, { items: [picklist(name)], deletes: [{ type: 'global-picklists', key: name }] });
    expect(both.status, show(both)).toBe(422);
    expect(codes(both)).toContain('TREE_INVALID');
  });

  test('a delete of a package row is ITEM_NOT_WRITABLE', async ({ request }) => {
    const rows = await call(request, admin, 'GET', '/api/admin/config/types/collections/items?filter[provenance]=core&page[size]=1');
    expect(rows.status, show(rows)).toBe(200);
    const row = resourcesOf(rows)[0];
    test.skip(row === undefined, 'the tenant has no core collection row');
    const refused = await planRaw(request, { items: [], deletes: [{ type: 'collections', key: String(row?.attributes.key) }] });
    expect(refused.status, show(refused)).toBe(422);
    expect(codes(refused)).toContain('ITEM_NOT_WRITABLE');
    expect(pointers(refused)).toContain('/data/attributes/deletes/0');
  });

  test('an apply whose deletes differ from its plan is PLAN_STALE', async ({ request }) => {
    const first = unique('acc_items');
    const second = unique('acc_items');
    const refs = [
      { type: 'global-picklists', key: first },
      { type: 'global-picklists', key: second },
    ];
    try {
      await write(request, [picklist(first), picklist(second)]);
      const planned = await plan(request, [], [refs[0] as Ref]);
      const stale = await applyRaw(request, [], refs, planned, true);
      expect(stale.status, show(stale)).toBe(409);
      expect(codes(stale)).toContain('PLAN_STALE');
      expect(await item(request, 'global-picklists', first)).not.toBeNull();
      expect(await item(request, 'global-picklists', second)).not.toBeNull();
    } finally {
      await remove(request, refs);
    }
  });

  test('items and files together, mode full or a bundle are refused', async ({ request }) => {
    const entry = picklist(unique('acc_items'));
    const withFiles = await planRaw(request, { items: [entry], files: [] });
    expect(withFiles.status, show(withFiles)).toBe(400);
    expect(codes(withFiles)).toContain('INVALID_PAYLOAD');
    const full = await planRaw(request, { items: [entry], mode: 'full' });
    expect(full.status, show(full)).toBe(400);
    expect(codes(full)).toContain('INVALID_PAYLOAD');
    const bundle = await planRaw(request, {
      items: [entry],
      bundle: { manifest: { formatVersion: 1, name: 'acc-items', version: '1.0.0', title: 'x', requires: {} } },
    });
    expect(bundle.status, show(bundle)).toBe(400);
    expect(codes(bundle)).toContain('INVALID_PAYLOAD');
  });

  test('no items and no deletes is TREE_EMPTY', async ({ request }) => {
    const empty = await planRaw(request, { items: [], deletes: [] });
    expect(empty.status, show(empty)).toBe(422);
    expect(codes(empty)).toContain('TREE_EMPTY');
  });

  test('two entries with one key are refused at the second', async ({ request }) => {
    const name = unique('acc_items');
    const twice = await planRaw(request, { items: [picklist(name), picklist(name, { description: 'again' })] });
    expect(twice.status, show(twice)).toBe(422);
    expect(codes(twice)).toContain('TREE_INVALID');
    expect(pointers(twice).some((pointer) => pointer.startsWith('/data/attributes/items/1'))).toBe(true);
  });

  test('an unknown type, a read-only type and a non-object content are refused', async ({ request }) => {
    const unknown = await planRaw(request, { items: [{ configType: 'no-such-type', content: { name: 'x' } }] });
    expect(unknown.status, show(unknown)).toBe(422);
    expect(codes(unknown)).toContain('TREE_INVALID');
    expect(pointers(unknown)).toContain('/data/attributes/items/0/configType');

    const readOnly = await planRaw(request, { items: [{ configType: 'permissions', content: { name: 'ACC_ITEMS', displayName: 'ACC_ITEMS', category: 'acc' } }] });
    expect(readOnly.status, show(readOnly)).toBe(422);
    expect(codes(readOnly)).toContain('ITEM_NOT_WRITABLE');

    const notObject = await planRaw(request, { items: [{ configType: 'global-picklists', content: ['x'] }] });
    expect(notObject.status, show(notObject)).toBe(422);
    expect(codes(notObject)).toContain('TREE_INVALID');
    expect(pointers(notObject)).toContain('/data/attributes/items/0/content');
  });

  test('a placeholder object in an item is refused', async ({ request }) => {
    const key = unique('acc_items');
    const refused = await planRaw(request, {
      items: [
        {
          configType: 'message-templates',
          content: { key, locale: 'en', name: key, subject: 'x', variables: [], html: { $knFile: 'sidecars/s~0.html' } },
        },
      ],
    });
    expect(refused.status, show(refused)).toBe(422);
    expect(codes(refused)).toContain('TREE_INVALID');
  });

  test("an environment value in an item is this tenant's value", async ({ request }) => {
    // edge.cors.allowed-origin-patterns is the one tenant setting at an x-kn-env position (spec
    // p2/20 → overlays), and a guard setting: a session's apply needs allowDestructive (spec p2/31 R49).
    const entry: Entry = {
      configType: 'setting-values',
      content: { key: 'edge.cors.allowed-origin-patterns', scope: 'tenant', value: ['https://acc-items.example.com'] },
    };
    let ref: Ref | null = null;
    try {
      const planned = await plan(request, [entry]);
      const step = planned.steps.find((candidate) => candidate.type === 'setting-values');
      expect(step, 'the plan writes the setting').toBeDefined();
      ref = { type: 'setting-values', key: String(step?.key) };
      const applied = await applyRaw(request, [entry], [], planned, true);
      expect(applied.status, show(applied)).toBe(201);
      const stored = await item(request, 'setting-values', ref.key);
      expect(JSON.stringify(stored)).toContain('https://acc-items.example.com');
    } finally {
      if (ref !== null) await remove(request, [ref]);
    }
  });

  test('a member without CUSTOMIZE_APPLICATION can plan items but not apply them', async ({ request }) => {
    const reader = need(member, 'MEMBER_TOKEN is not set');
    const entry = picklist(unique('acc_items'));
    const planned = await planRaw(request, { items: [entry] }, reader);
    test.skip(planned.status === 403, 'the member profile has no VIEW_SETUP on this stack');
    const result = planOf(planned);
    const refused = await applyRaw(request, [entry], [], result, false, reader);
    expect(refused.status, show(refused)).toBe(403);
  });

  test('a PAT cannot apply a delete without an approval', async ({ request }) => {
    const token = need(pat, 'API_PAT is not set');
    const name = unique('acc_items');
    const ref = { type: 'global-picklists', key: name };
    try {
      await write(request, [picklist(name)]);
      const planned = await plan(request, [], [ref], token);
      const refused = await applyRaw(request, [], [ref], planned, true, token);
      expect(refused.status, show(refused)).toBe(403);
      expect(codes(refused)).toContain('DESTRUCTIVE_NEEDS_SESSION');
      expect(await item(request, 'global-picklists', name)).not.toBeNull();
    } finally {
      await remove(request, [ref]);
    }
  });

  test('an items apply is logged in config-applies', async ({ request }) => {
    const name = unique('acc_items');
    try {
      const planned = await plan(request, [picklist(name)]);
      const applied = await applyRaw(request, [picklist(name)], [], planned, false);
      expect(applied.status, show(applied)).toBe(201);
      const data = applied.body.data;
      const id = isRecord(data) ? String(data.id) : '';
      const read = await call(request, admin, 'GET', `${APPLIES}/${id}`);
      expect(read.status, show(read)).toBe(200);
      const attributes = isRecord(read.body.data) && isRecord(read.body.data.attributes) ? read.body.data.attributes : {};
      expect(attributes).toMatchObject({ outcome: 'applied', mode: 'merge', planDigest: planned.digest });
      expect(JSON.stringify(read.body)).not.toContain('"items"');
    } finally {
      await remove(request, [{ type: 'global-picklists', key: name }]);
    }
  });
});
