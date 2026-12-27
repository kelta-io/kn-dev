/**
 * P8.17 — view and field checks at plan (kn-dev spec specs/p8/17-mcp-view-authoring.md §2 K2, K3,
 * §3 R9–R14, C1, §6 rows `plan-checks.spec.ts`).
 *
 * A config plan (`POST /api/admin/config/plans`, JSON:API) runs the definition-only save checks of
 * `ui-views`, `fields` and `validation-rules` (and p8/09's `metrics`) against the plan's end state: the stored items
 * with the plan's items laid over them and its deletes taken out. Any problem refuses the plan with
 * `422`, one error per problem, each with the apply's code, `meta.item` `{type, key}` and a
 * `source.pointer` into the request. A plan that passes keeps its digest; data checks still run
 * only at apply.
 *
 * Kelta Next suite. Every case takes `forSlice('p8/17')` (../../support/slices.ts): tagged `@p8-17`,
 * skipped until the stack has built the slice.
 *
 * Fixture (this file's own): `<p>_orders` title STRING, amount INTEGER, note STRING, stale STRING;
 * no rows until `› a data check still refuses at apply, atomically` adds one. Views are keyed
 * `acc.p817-view-…`. Cases plan without applying unless they say otherwise; what an apply writes is
 * removed after.
 *
 * Environment: ../../support/records.ts's. `› past config.plan.max-problems meta.truncated` lowers
 * the platform setting `config.plan.max-problems` to 10 and puts the old value back when
 * `ALLOW_MUTATION=1` and `PLATFORM_TOKEN` are set; without them it plans 201 problems against the
 * default (200).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createNamedCollection,
  createRecord,
  deleteCollection,
  errorsOf,
  gateOnRecordSlices,
  isRecord,
  resourcesOf,
  show,
  tenantA,
  uniqueName,
  type ApiError,
  type ApiResult,
  type Client,
  type UserCollection,
} from '../../support/records';
import { forSlice } from '../../support/slices';
import { ALLOW_MUTATION, findSettingValue, platform, removeSettingValue, writeSettingValue } from '../../support/tenancy';

type Json = Record<string, unknown>;

const PLANS = '/api/admin/config/plans';
const APPLIES = '/api/admin/config/applies';
const EXPORTS = '/api/admin/config/exports';
const MANIFEST = 'config-tree.json';
const MAX_PROBLEMS = 'config.plan.max-problems';

interface Entry {
  readonly configType: string;
  readonly content: Json;
}

interface Ref {
  readonly type: string;
  readonly key: string;
}

interface TreeFile {
  readonly path: string;
  readonly content: string;
}

interface Plan {
  readonly digest: string;
  readonly empty: boolean;
  readonly steps: Json[];
  readonly attributes: Json;
}

// ---------------------------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------------------------

async function pause(ms: number): Promise<void> {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

/** Retries a `503` (a replica converging) after its `Retry-After`, for up to a minute. */
async function whileBusy(attempt: () => Promise<ApiResult>): Promise<ApiResult> {
  const until = Date.now() + 60_000;
  for (;;) {
    const result = await attempt();
    if (result.status !== 503 || Date.now() > until) return result;
    const after = Number(result.headers['retry-after'] ?? '1');
    await pause(Math.min(Number.isFinite(after) && after > 0 ? after : 1, 5) * 1000);
  }
}

/** An items-form plan (spec p5/20). */
function planItems(request: APIRequestContext, items: readonly Entry[], deletes: readonly Ref[] = [], client: Client = tenantA): Promise<ApiResult> {
  return whileBusy(() =>
    call(request, client, 'POST', PLANS, { body: { data: { type: 'config-plans', attributes: { items, deletes } } }, timeout: 120_000 }),
  );
}

/** A files-form plan (spec p2/31): an authored tree in `mode`. */
function planFiles(request: APIRequestContext, files: readonly TreeFile[], mode: 'merge' | 'full'): Promise<ApiResult> {
  return whileBusy(() =>
    call(request, tenantA, 'POST', PLANS, {
      body: { data: { type: 'config-plans', attributes: { environment: 'default', mode, files } } },
      timeout: 120_000,
    }),
  );
}

function planOf(result: ApiResult): Plan {
  expect(result.status, show(result)).toBe(200);
  const data = result.body.data;
  const attributes = isRecord(data) && isRecord(data.attributes) ? data.attributes : {};
  const steps = Array.isArray(attributes.steps) ? attributes.steps.filter(isRecord) : [];
  return { digest: String(attributes.digest), empty: attributes.empty === true, steps, attributes };
}

function applyItems(
  request: APIRequestContext,
  items: readonly Entry[],
  deletes: readonly Ref[],
  digest: string,
  attributes: Json = {},
): Promise<ApiResult> {
  return whileBusy(() =>
    call(request, tenantA, 'POST', APPLIES, {
      body: {
        data: {
          type: 'config-applies',
          attributes: {
            items,
            deletes,
            planDigest: digest,
            touchesAdministrators: attributes.touchesAdministrators === true,
            allowDestructive: deletes.length > 0,
          },
        },
      },
      timeout: 180_000,
    }),
  );
}

/** Plans and applies; asserts both pass. */
async function write(request: APIRequestContext, items: readonly Entry[], deletes: readonly Ref[] = []): Promise<void> {
  const planned = planOf(await planItems(request, items, deletes));
  const applied = await applyItems(request, items, deletes, planned.digest, planned.attributes);
  expect(applied.status, show(applied)).toBe(201);
}

/** The stored content of one config item, or null. */
async function stored(request: APIRequestContext, type: string, key: string): Promise<Json | null> {
  const result = await whileBusy(() =>
    call(request, tenantA, 'GET', `/api/admin/config/types/${type}/items?filter[key]=${encodeURIComponent(key)}`),
  );
  expect(result.status, show(result)).toBe(200);
  const found = resourcesOf(result).find((item) => item.attributes.key === key) ?? resourcesOf(result)[0];
  return found === undefined || !isRecord(found.attributes.content) ? null : found.attributes.content;
}

/** Removes what a case applied; a missing item is fine. */
async function remove(request: APIRequestContext, refs: readonly Ref[]): Promise<void> {
  const present: Ref[] = [];
  for (const ref of refs) if ((await stored(request, ref.type, ref.key)) !== null) present.push(ref);
  if (present.length > 0) await write(request, [], present);
}

// ---------------------------------------------------------------------------------------------
// Items
// ---------------------------------------------------------------------------------------------

function viewKey(): string {
  return `acc.${uniqueName('p817-view').replace(/_/g, '-')}`;
}

/** A page header whose title is `title` (a binding or a literal). */
function header(id: string, title: unknown): Json {
  return { kind: 'component', id, type: 'kn.page-header', componentVersion: '1.0.0', props: { title }, slots: {}, events: {} };
}

/** The first row's `field`, from the query source `rows`. */
function bound(field: string): Json {
  return { $source: 'rows', path: ['data', 0, 'attributes', field] };
}

/** A `ui-views` item over `collection`, its source selecting `field`, with `nodes`. */
function view(key: string, collection: string, field: string, nodes: Json[], displayName = 'Acc p8/17 view'): Entry {
  return {
    configType: 'ui-views',
    content: {
      name: key,
      displayName,
      area: 'app',
      published: true,
      definition: {
        schemaVersion: 1,
        state: {},
        actions: {},
        sources: { rows: { kind: 'query', collection, select: [field], pageSize: 10 } },
        nodes,
      },
    },
  };
}

/** A valid view: its header shows the first row's `field`. */
function validView(key: string, collection: string, field = 'title'): Entry {
  return view(key, collection, field, [header('title', bound(field))]);
}

/** A view whose header title is the number 5: one `VIEW_PROP_INVALID` at `/definition/nodes/0/props/title`. */
function invalidView(key: string, collection: string): Entry {
  return view(key, collection, 'title', [header('title', 5)]);
}

function field(collection: string, name: string, extra: Json = {}): Entry {
  return { configType: 'fields', content: { collectionId: collection, name, fieldType: 'STRING', ...extra } };
}

function formula(collection: string, name: string, expression: string): Entry {
  return field(collection, name, { fieldType: 'FORMULA', formula: { expression, returnType: 'NUMBER' } });
}

function rule(collection: string, name: string, errorConditionFormula: string): Entry {
  return { configType: 'validation-rules', content: { collectionId: collection, name, errorConditionFormula, errorMessage: 'Not allowed' } };
}

/** A sum of a text field: `METRIC_INVALID` (spec p8/09 R3). */
function invalidMetric(collection: string): Entry {
  return {
    configType: 'metrics',
    content: {
      name: uniqueName('acc-p817-metric').replace(/_/g, '-'),
      displayName: 'Acc p8/17 metric',
      collection,
      measure: { kind: 'sum', field: 'title' },
      timeField: 'createdAt',
      dimensions: [],
    },
  };
}

// ---------------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------------

function itemOf(error: ApiError): Ref | null {
  const item = isRecord(error.meta) ? error.meta.item : undefined;
  return isRecord(item) ? { type: String(item.type), key: String(item.key) } : null;
}

function pointerOf(error: ApiError): string {
  return String(error.source?.pointer ?? '');
}

/** The answer is a refused plan: `422`, every error `status: "422"` with a code and `meta.item`. */
function refusedErrors(result: ApiResult): ApiError[] {
  expect(result.status, show(result)).toBe(422);
  const errors = errorsOf(result);
  expect(errors.length, show(result)).toBeGreaterThan(0);
  for (const error of errors) {
    expect(error.status, show(result)).toBe('422');
    expect(typeof error.code, show(result)).toBe('string');
    expect(itemOf(error), `meta.item in ${show(result)}`).not.toBeNull();
  }
  return errors;
}

/** The one error about `item` with `code`; fails when absent. */
function errorFor(errors: readonly ApiError[], code: string, item: Ref): ApiError {
  const found = errors.find((error) => error.code === code && itemOf(error)?.type === item.type && itemOf(error)?.key === item.key);
  expect(found, `${code} for ${item.type} '${item.key}' in ${JSON.stringify(errors)}`).toBeDefined();
  return found as ApiError;
}

function diagnosticOf(error: ApiError): unknown {
  return isRecord(error.meta) ? error.meta.diagnostic : undefined;
}

// ---------------------------------------------------------------------------------------------
// Trees
// ---------------------------------------------------------------------------------------------

/** p2/20's key spelling, for the short ASCII keys these cases make. */
function encodeKey(key: string): string {
  let caseMask = 0n;
  let letter = 0n;
  const name = Array.from(Buffer.from(key, 'utf8'))
    .map((byte) => {
      const c = String.fromCharCode(byte);
      if (/[A-Za-z]/.test(c)) {
        if (/[A-Z]/.test(c)) caseMask |= 1n << letter;
        letter += 1n;
      }
      return /[A-Za-z0-9_.-]/.test(c) ? c : `%${byte.toString(16).toUpperCase().padStart(2, '0')}`;
    })
    .join('');
  return caseMask === 0n ? name : `${name}~${caseMask.toString(16)}`;
}

function itemFile(type: string, key: string, content: Json): TreeFile {
  return { path: `${type}/k~${encodeKey(key)}.json`, content: `${JSON.stringify(content, null, 2)}\n` };
}

async function exportTree(request: APIRequestContext): Promise<TreeFile[]> {
  const result = await whileBusy(() =>
    call(request, tenantA, 'POST', EXPORTS, { body: { data: { type: 'config-exports', attributes: {} } }, timeout: 120_000 }),
  );
  expect(result.status, show(result)).toBe(200);
  const data = result.body.data;
  const files = isRecord(data) && isRecord(data.attributes) ? data.attributes.files : undefined;
  expect(Array.isArray(files), show(result)).toBe(true);
  return (files as unknown[]).filter(isRecord).map((file) => ({ path: String(file.path), content: String(file.content) }));
}

// ---------------------------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------------------------

test.describe('P8.17 view and field checks at plan', forSlice('p8/17'), () => {
  gateOnRecordSlices();

  let orders: UserCollection | null = null;
  const applied: Ref[] = [];

  test.beforeAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      orders = await createNamedCollection(context, tenantA, uniqueName('acc_p817_orders'), [
        { name: 'title', type: 'STRING' },
        { name: 'amount', type: 'INTEGER' },
        { name: 'note', type: 'STRING' },
        { name: 'stale', type: 'STRING' },
      ]);
    } finally {
      await context.dispose();
    }
  });

  test.afterAll(async ({ playwright }) => {
    test.setTimeout(180_000);
    const context = await playwright.request.newContext();
    try {
      await remove(context, applied.splice(0));
      if (orders !== null) await deleteCollection(context, tenantA, orders);
    } finally {
      await context.dispose();
    }
  });

  function ordersName(): string {
    if (orders === null) throw new Error('fixture not created');
    return orders.name;
  }

  // R9 ------------------------------------------------------------------------------------------

  test('an invalid view refuses the plan with VIEW_INVALID at its pointer', async ({ request }) => {
    const key = viewKey();
    const errors = refusedErrors(await planItems(request, [invalidView(key, ordersName())]));
    expect(errors, JSON.stringify(errors)).toHaveLength(1);
    const error = errorFor(errors, 'VIEW_INVALID', { type: 'ui-views', key });
    expect(diagnosticOf(error)).toBe('VIEW_PROP_INVALID');
    expect(pointerOf(error)).toBe('/data/attributes/items/0/content/definition/nodes/0/props/title');
    expect(typeof error.detail).toBe('string');
    expect(await stored(request, 'ui-views', key), 'a refused plan writes nothing').toBeNull();
  });

  test('an invalid field refuses the plan with its apply code', async ({ request }) => {
    const name = ordersName();
    const errors = refusedErrors(await planItems(request, [formula(name, 'bad_total', '(title')]));
    const error = errorFor(errors, 'FORMULA_INVALID', { type: 'fields', key: `${name}.bad_total` });
    expect(pointerOf(error)).toMatch(/^\/data\/attributes\/items\/0\/content\/formula(\/|$)/);
  });

  test('an invalid validation rule refuses the plan with its apply code', async ({ request }) => {
    const name = ordersName();
    for (const expression of ['NOPE(', 'ISBLANK(title) > 1', 'amount']) {
      const errors = refusedErrors(await planItems(request, [rule(name, 'acc_p817_bad', expression)]));
      expect(errors, expression).toHaveLength(1);
      expect(errors[0]?.code, expression).toBe('FORMULA_INVALID');
      expect(itemOf(errors[0] as ApiError)?.type).toBe('validation-rules');
      expect(pointerOf(errors[0] as ApiError)).toBe('/data/attributes/items/0/content/errorConditionFormula');
    }
  });

  test('a validation rule over a field the same plan adds compiles', async ({ request }) => {
    const name = ordersName();
    planOf(await planItems(request, [field(name, 'cap', { fieldType: 'INTEGER' }), rule(name, 'acc_p817_cap', 'cap > 10')]));
  });

  test('an unchanged invalid item is not checked', async ({ request }) => {
    test.setTimeout(240_000);
    // A stored view goes invalid without being written: it reads `stale`, which a later plan of
    // that field's delete alone removes (no view is written there, so none is checked, R9).
    const name = ordersName();
    const key = viewKey();
    const before = validView(key, name, 'stale');
    applied.push({ type: 'ui-views', key });
    await write(request, [before]);
    await write(request, [], [{ type: 'fields', key: `${name}.stale` }]);

    // The same item again: equal to the stored one, so not checked; the plan has no step.
    const same = planOf(await planItems(request, [before]));
    expect(same.empty, JSON.stringify(same.attributes)).toBe(true);
    expect(same.steps).toHaveLength(0);

    // Changed, it is checked, and its stored problem is now reported.
    const renamed = view(key, name, 'stale', [header('title', bound('stale'))], 'Acc p8/17 view, renamed');
    const errors = refusedErrors(await planItems(request, [renamed]));
    const error = errorFor(errors, 'VIEW_INVALID', { type: 'ui-views', key });
    expect(pointerOf(error)).toMatch(/^\/data\/attributes\/items\/0\/content\/definition\//);
  });

  // R10 -----------------------------------------------------------------------------------------

  test('a view over a collection the same plan creates passes', async ({ request }) => {
    const collection = uniqueName('acc_p817_new');
    const key = viewKey();
    const items: Entry[] = [
      { configType: 'collections', content: { name: collection, displayName: 'Acc p8/17 new' } },
      field(collection, 'title'),
      validView(key, collection),
    ];
    const planned = planOf(await planItems(request, items));
    const created = planned.steps.filter((step) => step.action === 'create').map((step) => `${String(step.type)} ${String(step.key)}`);
    expect(created).toEqual(expect.arrayContaining([`collections ${collection}`, `fields ${collection}.title`, `ui-views ${key}`]));
  });

  test('a view over a field the same plan deletes is refused', async ({ request }) => {
    const name = ordersName();
    const key = viewKey();
    const result = await planItems(request, [validView(key, name, 'note')], [{ type: 'fields', key: `${name}.note` }]);
    const errors = refusedErrors(result);
    const error = errorFor(errors, 'VIEW_INVALID', { type: 'ui-views', key });
    expect(pointerOf(error)).toMatch(/^\/data\/attributes\/items\/0\/content\/definition\//);
    // The same view alone passes: the field is stored.
    planOf(await planItems(request, [validView(key, name, 'note')]));
  });

  test('a formula over a field the same plan adds compiles', async ({ request }) => {
    const name = ordersName();
    const planned = planOf(await planItems(request, [field(name, 'qty', { fieldType: 'INTEGER' }), formula(name, 'double_qty', 'qty * 2')]));
    const created = planned.steps.filter((step) => step.action === 'create').map((step) => String(step.key));
    expect(created).toEqual(expect.arrayContaining([`${name}.qty`, `${name}.double_qty`]));
  });

  // R12 -----------------------------------------------------------------------------------------

  test('every problem of every item at once', async ({ request }) => {
    const name = ordersName();
    const first = viewKey();
    const second = viewKey();
    const items: Entry[] = [
      view(first, name, 'title', [header('one', 5), header('two', 6)]),
      invalidView(second, name),
      formula(name, 'bad_total', '(title'),
    ];
    const errors = refusedErrors(await planItems(request, items));
    expect(errors, JSON.stringify(errors)).toHaveLength(4);
    const pointers = errors.map(pointerOf);
    expect(pointers).toEqual(
      expect.arrayContaining([
        '/data/attributes/items/0/content/definition/nodes/0/props/title',
        '/data/attributes/items/0/content/definition/nodes/1/props/title',
        '/data/attributes/items/1/content/definition/nodes/0/props/title',
      ]),
    );
    expect(pointers.some((pointer) => pointer.startsWith('/data/attributes/items/2/content/formula'))).toBe(true);
    errorFor(errors, 'VIEW_INVALID', { type: 'ui-views', key: first });
    errorFor(errors, 'VIEW_INVALID', { type: 'ui-views', key: second });
    errorFor(errors, 'FORMULA_INVALID', { type: 'fields', key: `${name}.bad_total` });
  });

  test('metric, view and field problems in one answer', async ({ request }) => {
    const name = ordersName();
    const metric = invalidMetric(name);
    const key = viewKey();
    const errors = refusedErrors(await planItems(request, [metric, invalidView(key, name), formula(name, 'bad_total', '(title')]));
    const metricError = errorFor(errors, 'METRIC_INVALID', { type: 'metrics', key: String(metric.content.name) });
    expect(pointerOf(metricError)).toMatch(/^\/data\/attributes\/items\/0\/content\//);
    expect(pointerOf(errorFor(errors, 'VIEW_INVALID', { type: 'ui-views', key }))).toMatch(/^\/data\/attributes\/items\/1\/content\/definition\//);
    expect(pointerOf(errorFor(errors, 'FORMULA_INVALID', { type: 'fields', key: `${name}.bad_total` }))).toMatch(
      /^\/data\/attributes\/items\/2\/content\/formula/,
    );
  });

  test('past config.plan.max-problems meta.truncated', async ({ request }) => {
    test.setTimeout(300_000);
    const name = ordersName();
    const lowered = ALLOW_MUTATION && platform !== null;
    // With the platform operator, 10 (the least allowed) and 12 problems; without, the default
    // (200) and 201 problems. One invalid view is one problem.
    const max = lowered ? 10 : 200;
    const items = Array.from({ length: max + (lowered ? 2 : 1) }, () => invalidView(viewKey(), name));
    const check = (result: ApiResult): void => {
      const errors = refusedErrors(result);
      expect(errors.length, `at most ${max} errors`).toBe(max);
      errors.slice(0, -1).forEach((error) => expect(isRecord(error.meta) ? error.meta.truncated : undefined).toBeUndefined());
      const last = errors[errors.length - 1] as ApiError;
      expect(isRecord(last.meta) ? last.meta.truncated : undefined, JSON.stringify(last)).toBe(true);
    };
    if (!lowered || platform === null) {
      check(await planItems(request, items));
      return;
    }
    const operator = platform;
    const before = await findSettingValue(request, operator, MAX_PROBLEMS, 'platform');
    const written = await writeSettingValue(request, operator, MAX_PROBLEMS, max, 'platform');
    expect([200, 201], JSON.stringify(written.body)).toContain(written.status);
    try {
      // The value reaches core through ConfigChanged.
      await expect.poll(async () => errorsOf(await planItems(request, items)).length, { timeout: 30_000 }).toBe(max);
      check(await planItems(request, items));
    } finally {
      if (before === null) await removeSettingValue(request, operator, MAX_PROBLEMS, 'platform');
      else await writeSettingValue(request, operator, MAX_PROBLEMS, before.value, 'platform');
    }
  });

  test('files form points at files and names the item', async ({ request }) => {
    const key = viewKey();
    const content = invalidView(key, ordersName()).content;
    const errors = refusedErrors(await planFiles(request, [itemFile('ui-views', key, content)], 'merge'));
    const error = errorFor(errors, 'VIEW_INVALID', { type: 'ui-views', key });
    expect(pointerOf(error)).toBe('/data/attributes/files');
    expect(error.detail ?? '').toMatch(new RegExp(`^ui-views '${key.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}' /definition/nodes/0/props/title: `));
    expect(diagnosticOf(error)).toBe('VIEW_PROP_INVALID');
  });

  // R13 -----------------------------------------------------------------------------------------

  test('a non-delegated caller is checked as the apply checks', async ({ request }) => {
    const name = ordersName();
    const key = viewKey();
    const invalid = [invalidView(key, name)];
    const planned = errorFor(refusedErrors(await planItems(request, invalid)), 'VIEW_INVALID', { type: 'ui-views', key });
    // The apply of the same request refuses with the same code, whatever digest it carries: here
    // the digest of the valid view's plan.
    const valid = planOf(await planItems(request, [validView(key, name)]));
    const result = await applyItems(request, invalid, [], valid.digest, valid.attributes);
    const applied = errorFor(refusedErrors(result), 'VIEW_INVALID', { type: 'ui-views', key });
    expect(diagnosticOf(applied)).toBe(diagnosticOf(planned));
    expect(pointerOf(applied)).toBe(pointerOf(planned));
    expect(await stored(request, 'ui-views', key), 'a refused apply writes nothing').toBeNull();
  });

  // K2 ------------------------------------------------------------------------------------------

  test('a data check still refuses at apply, atomically', async ({ request }) => {
    test.setTimeout(240_000);
    const name = ordersName();
    await createRecord(request, tenantA, name, { title: 'a row' });
    const required = `must_${Date.now().toString(36)}`;
    const picklist = uniqueName('acc_p817_pick');
    const items: Entry[] = [
      { configType: 'global-picklists', content: { name: picklist, values: [{ value: 'low' }, { value: 'high' }] } },
      field(name, required, { required: true }),
    ];
    // The plan reads no record: it passes.
    const planned = planOf(await planItems(request, items));
    const result = await applyItems(request, items, [], planned.digest, planned.attributes);
    if (result.status === 201) applied.push({ type: 'fields', key: `${name}.${required}` }, { type: 'global-picklists', key: picklist });
    expect(result.status, show(result)).toBeGreaterThanOrEqual(400);
    expect(result.status, show(result)).toBeLessThan(500);
    expect(await stored(request, 'fields', `${name}.${required}`), 'the field is not written').toBeNull();
    expect(await stored(request, 'global-picklists', picklist), 'nothing of the apply is written').toBeNull();
  });

  // K3, R14 -------------------------------------------------------------------------------------

  test("a checked plan's digest is the unchecked plan's", async ({ request }) => {
    const name = ordersName();
    const key = viewKey();
    const items = [validView(key, name)];
    // The checks add nothing to the plan: a plan with checked items answers the same members as
    // one with none (a picklist), and the same digest each time.
    const checked = planOf(await planItems(request, items));
    const unchecked = planOf(await planItems(request, [{ configType: 'global-picklists', content: { name: uniqueName('acc_p817_pick'), values: [{ value: 'low' }] } }]));
    expect(Object.keys(checked.attributes).sort()).toEqual(Object.keys(unchecked.attributes).sort());
    expect(checked.digest).toMatch(/\S/);
    expect(planOf(await planItems(request, items)).digest).toBe(checked.digest);
    // And the apply, which runs every check again, accepts that digest.
    applied.push({ type: 'ui-views', key });
    const result = await applyItems(request, items, [], checked.digest, checked.attributes);
    expect(result.status, show(result)).toBe(201);
    expect(await stored(request, 'ui-views', key)).not.toBeNull();
  });

  // C1 ------------------------------------------------------------------------------------------

  test('a tree exported before R1 plans as an authored tree', async ({ request }) => {
    test.setTimeout(240_000);
    const key = viewKey();
    applied.push({ type: 'ui-views', key });
    await write(request, [validView(key, ordersName())]);
    const files = await exportTree(request);
    expect(files.some((file) => file.path === `ui-views/k~${encodeKey(key)}.json`), 'the export holds the view').toBe(true);
    // The type's schemaHash lives only in the sealed tree's manifest, and the plan refuses a sealed
    // tree whose hash differs (TREE_INVALID). An authored tree (the one a repository keeps: no
    // manifest) carries no hash, so one exported before R1 moved the hash plans as it did.
    const manifest = files.find((file) => file.path === MANIFEST);
    if (manifest !== undefined) {
      const types = (JSON.parse(manifest.content) as Json).types;
      expect(isRecord(types) && isRecord(types['ui-views']) ? types['ui-views'].schemaHash : undefined).toEqual(expect.any(String));
    }
    const authored = files.filter((file) => file.path !== MANIFEST);
    const planned = planOf(await planFiles(request, authored, 'full'));
    expect(planned.digest).toMatch(/\S/);
  });
});

/**
 * P8.24 R24 (specs/p8/24-conditional-record-blocks.md): a `visibleWhen` that does not compile is a
 * plan problem at its own pointer.
 */
test.describe('P8.24 a condition is checked at plan', forSlice('p8/24'), () => {
  gateOnRecordSlices();

  test('a bad visibleWhen is a plan problem at its pointer', async ({ request }) => {
    test.setTimeout(180_000);
    const orders = await createNamedCollection(request, tenantA, uniqueName('p824_orders'), [{ name: 'title', type: 'STRING' }]);
    try {
      const key = viewKey();
      const section = { kind: 'component', id: 'when', type: 'kn.record-section', componentVersion: '1.0.0', props: { title: 'When' }, slots: {}, events: {}, visibleWhen: 'missing == 1' };
      const page = view(key, orders.name, 'title', [{ kind: 'component', id: 'page', type: 'kn.record-detail', componentVersion: '1.0.0',
        props: { collection: orders.name, id: { $route: 'id' } }, slots: { body: [section] }, events: {} }]);
      const errors = refusedErrors(await planItems(request, [page]));
      const error = errorFor(errors, 'VIEW_INVALID', { type: 'ui-views', key });
      expect(diagnosticOf(error)).toBe('VIEW_WHEN_INVALID');
      expect(pointerOf(error)).toBe('/data/attributes/items/0/content/definition/nodes/0/slots/body/0/visibleWhen');
    } finally {
      await deleteCollection(request, tenantA, orders);
    }
  });
});
