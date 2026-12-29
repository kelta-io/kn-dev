/**
 * P2.09 — the component catalog: the `components` collection, its descriptors, and the route
 * targets and record actions that name them (spec: kn-dev/specs/p2/09-component-catalog.md, §2 R1–R7,
 * §3 C1–C5).
 *
 * Kelta Next only. Status (2026-11-02): written with the spec; not yet run. Every case is tagged
 * `@p2-09` and skips until slice p2/09 is built (`forSlice('p2/09')`, ../support/slices.ts).
 * "the setup bundle exposes only catalogued keys" also needs slice p2/09a's bundle: it skips while
 * `/ui/setup/ui-manifest.json` answers 404 (a gate run fails on a skip, so the gate still sees it).
 *
 * Read-only: no case writes anything that succeeds.
 *
 * Environment: ../support/tenancy.ts (API_BASE_URL, API_TOKEN, MEMBER_TOKEN, EDGE_URL, KN_PHASE,
 * KN_SLICES).
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  WAITS,
  admin,
  anonymous,
  call,
  edgeUrl,
  expectError,
  gateOnTenancySlices,
  isRecord,
  member,
  need,
  resourcesOf,
  type Client,
  type Resource,
} from '../support/tenancy';
import { forSlice } from '../support/slices';

// Phase 1's slices this suite needs; slice p2/09 itself is each describe's forSlice('p2/09').
gateOnTenancySlices();

// ---------------------------------------------------------------------------------------------
// The spec's facts
// ---------------------------------------------------------------------------------------------

const KEY = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
const SEMVER = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
const NAME = /^[a-z][a-zA-Z0-9]*$/;
const CATEGORY = /^[a-z][a-z0-9-]*$/;
const PART_ID = /^[a-z][a-z0-9-]*(-\{[a-z][a-zA-Z]*\})?$/;
const PLACEMENTS = ['record-action', 'route', 'slot', 'view'];
/** JSON:API 1.1 forbids these inside a complex attribute value; `type` and `id` only at the top level. */
const RESERVED_PROP_NAMES = ['links', 'relationships'];
const ATTRIBUTES = [
  'a11y',
  'category',
  'codeExport',
  'description',
  'displayName',
  'events',
  'framesPage',
  'icon',
  'key',
  'placements',
  'propsSchema',
  'renderers',
  'slots',
  'stateInit',
  'surface',
  'testIds',
  'version',
];
/** component.v1's optional members: `authorPermission` (spec p2/41 C7) and `bundle` (p2/33 C7). */
const OPTIONAL_ATTRIBUTES = ['authorPermission', 'bundle'];
const AUDIT = ['createdAt', 'createdBy', 'updatedAt', 'updatedBy'];
/** The props dialect's keywords (spec → The descriptor). */
const PROP_KEYWORDS = new Set([
  'type',
  'title',
  'description',
  'default',
  'examples',
  'enum',
  'const',
  'minLength',
  'maxLength',
  'pattern',
  'minimum',
  'maximum',
  'format',
  'items',
  'minItems',
  'maxItems',
  'uniqueItems',
  'properties',
  'required',
  'additionalProperties',
  'anyOf',
  'x-kn-ref',
  'x-kn-widget',
  'x-kn-order',
  'x-kn-bindable',
  // Spec p2/41 R16: the prop names the collection or config type the component writes.
  'x-kn-writes',
  // Spec p6/06 C17: the prop names the view state entry a view input writes.
  'x-kn-state',
  // Spec p4/16 G2: the prop names one of the view's declared sources.
  'x-kn-source',
  // Kn-dev spec p8/14 R5, R14: the prop holds an icon name, or a value format.
  'x-kn-icon',
  'x-kn-value-format',
  // Spec p2/35 R33: a string prop whose literal or message text can be edited in place.
  'x-kn-inline',
  // Kn-dev spec p8/40 R1: the prop names a field.
  'x-kn-field',
]);

/**
 * Spec → Seeded entries: the route components. Slice p2/41 made the setup pages views of setup
 * blocks (`bundle: setup`, placement `view`), so a setup route targets a view, not a component.
 */
const ROUTE_KEYS = [
  'kn.record-detail',
  'kn.record-form',
  'kn.record-list',
  'shell.access-denied',
  'shell.app-home',
  'shell.change-password',
];
const RECORD_ACTION_KEYS = ['core.users.sign-in-link'];
/** A sample of the code-only entries (C5): primitives, layout and providers. */
const CODE_ONLY_KEYS = ['kn.button', 'kn.dialog', 'kn.page', 'kn.section', 'kn.field-value', 'kn.blocks-provider'];

// ---------------------------------------------------------------------------------------------
// Helpers
// ---------------------------------------------------------------------------------------------

const PAGE_SIZE = 100;

/** Every row of a collection, page by page. */
async function readAll(request: APIRequestContext, client: Client, collection: string): Promise<Resource[]> {
  const rows: Resource[] = [];
  for (let page = 1; page <= 50; page += 1) {
    const result = await call(request, client, 'GET', `/api/${collection}?page[size]=${PAGE_SIZE}&page[number]=${page}`);
    expect(result.status, JSON.stringify(result.body)).toBe(200);
    const batch = resourcesOf(result);
    rows.push(...batch);
    if (batch.length < PAGE_SIZE) {
      return rows;
    }
  }
  throw new Error(`${collection} has more than ${50 * PAGE_SIZE} rows`);
}

async function catalog(request: APIRequestContext): Promise<Map<string, Resource>> {
  const rows = await readAll(request, admin, 'components');
  return new Map(rows.map((row) => [String(row.attributes.key), row]));
}

function placementsOf(row: Resource | undefined): string[] {
  const placements = row?.attributes.placements;
  return Array.isArray(placements) ? placements.map(String) : [];
}

interface ComponentTarget {
  readonly route: string;
  readonly ref: string;
  readonly params: Record<string, unknown>;
}

/**
 * Every place that hands `kn.record-detail` its record actions: a component route's params, or a
 * view node's props (slice p2/41 seeds the users detail page as the view `core.users.detail`).
 */
async function offeredActions(request: APIRequestContext): Promise<{ where: string; actions: unknown[] }[]> {
  const offered = (await componentTargets(request))
    .filter((target) => target.ref === 'kn.record-detail' && Array.isArray(target.params.actions))
    .map((target) => ({ where: target.route, actions: target.params.actions as unknown[] }));
  const visit = (view: string, nodes: unknown): void => {
    if (!Array.isArray(nodes)) return;
    for (const node of nodes.filter(isRecord)) {
      const props = isRecord(node.props) ? node.props : {};
      if (node.type === 'kn.record-detail' && Array.isArray(props.actions)) {
        offered.push({ where: `${view} › ${String(node.id)}`, actions: props.actions });
      }
      for (const slot of Object.values(isRecord(node.slots) ? node.slots : {})) visit(view, slot);
    }
  };
  for (const view of await readAll(request, admin, 'ui-views')) {
    const definition = view.attributes.definition;
    if (isRecord(definition)) visit(String(view.attributes.name), definition.nodes);
  }
  return offered;
}

/** Every string an entry's props schema enumerates: the keys a placed component names by prop. */
function enumerated(entries: Map<string, Resource>): Set<string> {
  const named = new Set<string>();
  const visit = (value: unknown): void => {
    if (Array.isArray(value)) value.forEach(visit);
    else if (isRecord(value)) {
      if (Array.isArray(value.enum)) for (const item of value.enum) if (typeof item === 'string') named.add(item);
      Object.values(value).forEach(visit);
    }
  };
  for (const row of entries.values()) if (placementsOf(row).length > 0) visit(row.attributes.propsSchema);
  return named;
}

/** Whether a prop schema names catalog entries by key (`x-kn-ref` to `components`). */
function refersToComponents(schema: unknown): boolean {
  return isRecord(schema) && isRecord(schema['x-kn-ref']) && schema['x-kn-ref'].type === 'components';
}

/**
 * The keys seeded views name through a placed component's props that refer to catalog entries
 * (`x-kn-ref` to `components`, as a string or as an object's values): `kn.config-editor`'s
 * `fieldEditors` names a field editor (kn-dev spec p5/05 C14, p8/14 R27, R28) this way.
 */
async function namedByViews(request: APIRequestContext, entries: Map<string, Resource>): Promise<Set<string>> {
  const named = new Set<string>();
  const visit = (nodes: unknown): void => {
    if (!Array.isArray(nodes)) return;
    for (const node of nodes.filter(isRecord)) {
      const schema = entries.get(String(node.type))?.attributes.propsSchema;
      const properties = isRecord(schema) && isRecord(schema.properties) ? schema.properties : {};
      for (const [name, value] of Object.entries(isRecord(node.props) ? node.props : {})) {
        const prop = properties[name];
        if (refersToComponents(prop) && typeof value === 'string') named.add(value);
        if (isRecord(prop) && refersToComponents(prop.additionalProperties) && isRecord(value)) {
          for (const item of Object.values(value)) if (typeof item === 'string') named.add(item);
        }
      }
      for (const slot of Object.values(isRecord(node.slots) ? node.slots : {})) visit(slot);
    }
  };
  for (const view of await readAll(request, admin, 'ui-views')) {
    const definition = view.attributes.definition;
    if (isRecord(definition)) visit(definition.nodes);
  }
  return named;
}

async function componentTargets(request: APIRequestContext): Promise<ComponentTarget[]> {
  const routes = await readAll(request, admin, 'ui-routes');
  const targets: ComponentTarget[] = [];
  for (const route of routes) {
    const target = route.attributes.target;
    if (isRecord(target) && target.kind === 'component') {
      targets.push({
        route: String(route.attributes.name),
        ref: String(target.ref),
        params: isRecord(target.params) ? target.params : {},
      });
    }
  }
  return targets;
}

/** Walks a props-dialect schema; `check` sees each prop with its dotted path. */
function walkProps(
  schema: Record<string, unknown>,
  path: string,
  check: (path: string, prop: Record<string, unknown>) => void,
): void {
  const properties = schema.properties;
  if (isRecord(properties)) {
    for (const [name, prop] of Object.entries(properties)) {
      const here = path === '' ? name : `${path}.${name}`;
      expect(NAME.test(name), `prop name ${here}`).toBe(true);
      expect(RESERVED_PROP_NAMES, `prop name ${here}`).not.toContain(name);
      expect(isRecord(prop), `prop ${here} is an object schema`).toBe(true);
      if (isRecord(prop)) {
        check(here, prop);
        walkProps(prop, here, check);
      }
    }
  }
  for (const nested of [schema.items, schema.additionalProperties]) {
    if (isRecord(nested)) {
      check(`${path}[]`, nested);
      walkProps(nested, `${path}[]`, check);
    }
  }
  if (Array.isArray(schema.anyOf)) {
    for (const branch of schema.anyOf.filter(isRecord)) {
      check(`${path}|`, branch);
      walkProps(branch, `${path}|`, check);
    }
  }
}

function expectDialect(key: string, propsSchema: unknown): void {
  expect(isRecord(propsSchema), `${key}: propsSchema`).toBe(true);
  const schema = propsSchema as Record<string, unknown>;
  expect(schema.type, `${key}: propsSchema.type`).toBe('object');
  expect(schema.additionalProperties, `${key}: propsSchema is closed`).toBe(false);
  expect(isRecord(schema.properties), `${key}: propsSchema.properties`).toBe(true);
  walkProps(schema, '', (path, prop) => {
    for (const keyword of Object.keys(prop)) {
      expect(PROP_KEYWORDS.has(keyword), `${key}: ${path} uses ${keyword}, outside the props dialect`).toBe(true);
    }
    if ('x-kn-inline' in prop) {
      expect(prop['x-kn-inline'], `${key}: ${path} x-kn-inline`).toBe(true);
      expect(prop.type, `${key}: ${path} x-kn-inline is a string prop`).toBe('string');
    }
  });
}

function expectDescriptor(row: Resource): void {
  const a = row.attributes;
  const key = String(a.key);
  expect(row.type).toBe('components');
  const names = Object.keys(a).filter((name) => !AUDIT.includes(name) && !OPTIONAL_ATTRIBUTES.includes(name));
  expect(names.sort(), key).toEqual(ATTRIBUTES);
  if (a.bundle !== undefined) expect([null, 'setup'], `${key}: bundle`).toContain(a.bundle);
  if (a.authorPermission !== undefined && a.authorPermission !== null) {
    expect(typeof a.authorPermission, `${key}: authorPermission`).toBe('string');
  }
  expect(KEY.test(key), `key ${key}`).toBe(true);
  expect(typeof a.displayName === 'string' && a.displayName !== '', `${key}: displayName`).toBe(true);
  expect(CATEGORY.test(String(a.category)), `${key}: category`).toBe(true);
  expect(SEMVER.test(String(a.version)), `${key}: version ${String(a.version)}`).toBe(true);

  expect(Array.isArray(a.placements), `${key}: placements`).toBe(true);
  const placements = placementsOf(row);
  expect(new Set(placements).size, `${key}: placements are distinct`).toBe(placements.length);
  for (const placement of placements) {
    expect(PLACEMENTS, `${key}: placement`).toContain(placement);
  }

  if (a.codeExport !== null) {
    expect(isRecord(a.codeExport), `${key}: codeExport`).toBe(true);
    const codeExport = a.codeExport as Record<string, unknown>;
    expect(String(codeExport.module), `${key}: codeExport.module`).toMatch(/^@kn\/[a-z][a-z0-9-]*$/);
    expect(String(codeExport.name), `${key}: codeExport.name`).toMatch(/^[A-Z][A-Za-z0-9]*$/);
  }

  expectDialect(key, a.propsSchema);

  expect(Array.isArray(a.events), `${key}: events`).toBe(true);
  const events = (a.events as unknown[]).filter(isRecord);
  expect(events.length, `${key}: events are objects`).toBe((a.events as unknown[]).length);
  for (const event of events) {
    expect(NAME.test(String(event.name)), `${key}: event ${String(event.name)}`).toBe(true);
    expect(typeof event.description === 'string' && event.description !== '', `${key}: event description`).toBe(true);
    if (event.payloadSchema !== null) {
      expect(isRecord(event.payloadSchema), `${key}: ${String(event.name)} payloadSchema`).toBe(true);
    }
  }
  expect(events.map((event) => String(event.name)), `${key}: events by name`).toEqual(
    events.map((event) => String(event.name)).sort(),
  );

  expect(Array.isArray(a.slots), `${key}: slots`).toBe(true);
  const slots = (a.slots as unknown[]).filter(isRecord);
  for (const slot of slots) {
    expect(NAME.test(String(slot.name)), `${key}: slot ${String(slot.name)}`).toBe(true);
    expect(typeof slot.multiple, `${key}: slot ${String(slot.name)} multiple`).toBe('boolean');
  }

  expect(isRecord(a.testIds), `${key}: testIds`).toBe(true);
  const testIds = a.testIds as Record<string, unknown>;
  if (testIds.root !== null) {
    expect(String(testIds.root), `${key}: testIds.root`).toMatch(/^[a-z][a-z0-9-]*$/);
  }
  expect(Array.isArray(testIds.parts), `${key}: testIds.parts`).toBe(true);
  for (const part of (testIds.parts as unknown[]).filter(isRecord)) {
    expect(PART_ID.test(String(part.id)), `${key}: test id part ${String(part.id)}`).toBe(true);
    expect(typeof part.description === 'string' && part.description !== '', `${key}: part description`).toBe(true);
  }

  expect(isRecord(a.a11y), `${key}: a11y`).toBe(true);
  const a11y = a.a11y as Record<string, unknown>;
  expect(typeof a11y.pattern === 'string' && a11y.pattern !== '', `${key}: a11y.pattern`).toBe(true);
  expect(Array.isArray(a11y.keyboard), `${key}: a11y.keyboard`).toBe(true);
}

function kebab(name: string): string {
  return name.replace(/([a-z0-9])([A-Z])/g, '$1-$2').replace(/([A-Z])([A-Z][a-z])/g, '$1-$2').toLowerCase();
}

// ---------------------------------------------------------------------------------------------
// Cases
// ---------------------------------------------------------------------------------------------

test.describe('P2.09 component catalog', forSlice('p2/09'), () => {
  test("the catalog lists the shell's pages and blocks", async ({ request }) => {
    // R1, C1: the vocabulary through the generic record API
    const entries = await catalog(request);
    for (const key of ROUTE_KEYS) {
      expect(placementsOf(entries.get(key)), `${key} is a route component`).toContain('route');
    }
    for (const key of RECORD_ACTION_KEYS) {
      expect(placementsOf(entries.get(key)), `${key} is a record action`).toContain('record-action');
    }
    for (const key of CODE_ONLY_KEYS) {
      expect(entries.has(key), `${key} is catalogued`).toBe(true);
    }
  });

  test('every entry is a well-formed descriptor', async ({ request }) => {
    // C2, R3, R7, R8: component.v1, read back through the API
    const rows = await readAll(request, admin, 'components');
    expect(rows.length).toBeGreaterThan(ROUTE_KEYS.length);
    const keys = rows.map((row) => String(row.attributes.key));
    expect(new Set(keys).size, 'keys are unique').toBe(keys.length);
    for (const row of rows) {
      expectDescriptor(row);
    }
  });

  test('every exported component is code-importable or placed', async ({ request }) => {
    // C3: a kn.* entry is an export of @kn/ui or @kn/blocks, named after it; only pages and
    // actions that the shell or a bundle loads by key have no code export. An unplaced one is an
    // action a placed component names by prop (kn.collection-wizard's `submit`: core.collections.create).
    // A setup block (spec p2/41 → Pages and chrome become blocks: `bundle: setup`, placement
    // `view`) is loaded by key from the setup bundle, so it has no code export either. A field
    // editor a seeded view names in a config editor's `fieldEditors` (kn-dev spec p8/14 R27, R28)
    // is named by prop too.
    const entries = await catalog(request);
    const named = enumerated(entries);
    for (const key of await namedByViews(request, entries)) named.add(key);
    for (const [key, row] of entries) {
      const codeExport = row.attributes.codeExport;
      if (row.attributes.bundle === 'setup') {
        expect(codeExport, `${key} is setup bundle code, loaded by key`).toBeNull();
        expect(placementsOf(row).length > 0 || named.has(key), `${key} has no code export, so it is placed`).toBe(true);
      } else if (key.startsWith('kn.') && codeExport === null) {
        // The shell's own runtime blocks (kn-shell `views/shellBlocks.tsx`: kn.file-input, spec
        // p6/04; kn.documents, p6/12) are loaded by key, like setup blocks.
        expect(placementsOf(row).length > 0 || named.has(key), `${key} has no code export, so it is placed`).toBe(true);
      } else if (key.startsWith('kn.')) {
        const named = codeExport as Record<string, unknown>;
        expect(['@kn/blocks', '@kn/ui'], `${key}'s module`).toContain(named.module);
        expect(`kn.${kebab(String(named.name))}`, `${key} is named after its export`).toBe(key);
      } else if (codeExport === null) {
        expect(placementsOf(row).length > 0 || named.has(key), `${key} has no code export, so it is placed`).toBe(true);
      }
    }
  });

  test('only pages and record actions are placed', async ({ request }) => {
    // C5, as slices p2/29 and p2/41 extend it: a primitive or layout block may be placed in a view,
    // never as a route or a record action; providers stay code only; setup code is placed only in
    // views or as a record action
    for (const [key, row] of await catalog(request)) {
      const placements = placementsOf(row);
      for (const placement of placements) {
        expect(PLACEMENTS, key).toContain(placement);
      }
      const category = String(row.attributes.category);
      if (category === 'providers') {
        expect(placements, `${key} is code only`).toEqual([]);
      }
      if (['layout', 'primitives'].includes(category)) {
        expect(placements.filter((p) => p === 'route' || p === 'record-action'), `${key} is no page or action`).toEqual([]);
      }
      if (row.attributes.bundle === 'setup') {
        expect(placements.filter((p) => p !== 'view' && p !== 'record-action'), `${key} is setup code`).toEqual([]);
      }
    }
  });

  test('the catalog is read-only', async ({ request }) => {
    // C1: package rows only
    const entries = await catalog(request);
    const row = entries.get('kn.record-list');
    expect(row, 'kn.record-list').toBeDefined();
    const id = String(row?.id);
    expectError(
      await call(request, admin, 'POST', '/api/components', {
        data: {
          type: 'components',
          attributes: { ...row?.attributes, key: 'acc-p209.not-allowed', displayName: 'Not allowed' },
        },
      }),
      403,
      'READ_ONLY_COLLECTION',
    );
    expectError(
      await call(request, admin, 'PATCH', `/api/components/${id}`, {
        data: { type: 'components', id, attributes: { displayName: 'Renamed' } },
      }),
      403,
      'READ_ONLY_COLLECTION',
    );
    expectError(await call(request, admin, 'DELETE', `/api/components/${id}`), 403, 'READ_ONLY_COLLECTION');
    const after = await catalog(request);
    expect(after.get('kn.record-list')?.attributes.displayName).toBe(row?.attributes.displayName);
    expect(after.has('acc-p209.not-allowed')).toBe(false);
  });

  test('a member reads the catalog; an anonymous caller does not', async ({ request }) => {
    // R4: platform data, no read permission beyond API access
    const memberClient = need(member, WAITS.member);
    const own = await call(request, memberClient, 'GET', '/api/components?filter[key][eq]=kn.record-list');
    expect(own.status, JSON.stringify(own.body)).toBe(200);
    expect(resourcesOf(own).map((row) => row.attributes.key)).toEqual(['kn.record-list']);
    expectError(await call(request, anonymous, 'GET', '/api/components'), 401);
  });

  test('every component route target names a route component', async ({ request }) => {
    // R5, C4 (P2): the seeded routes resolve
    const entries = await catalog(request);
    const targets = await componentTargets(request);
    expect(targets.length).toBeGreaterThan(0);
    for (const target of targets) {
      expect(placementsOf(entries.get(target.ref)), `${target.route} → ${target.ref}`).toContain('route');
    }
  });

  test('every record action a route offers is a record-action component', async ({ request }) => {
    // C4 (P3): kn.record-detail's `actions`
    const entries = await catalog(request);
    const offered = await offeredActions(request);
    expect(offered.length, 'the users detail page offers record actions').toBeGreaterThan(0);
    for (const { where, actions } of offered) {
      for (const action of actions) {
        expect(placementsOf(entries.get(String(action))), `${where} offers ${String(action)}`).toContain('record-action');
      }
    }
  });

  test('seeded route params name only declared props', async ({ request }) => {
    // R2: the descriptors describe what core's routes pass (spec → Seeded entries)
    const entries = await catalog(request);
    for (const target of await componentTargets(request)) {
      const schema = entries.get(target.ref)?.attributes.propsSchema;
      expect(isRecord(schema), `${target.ref}'s propsSchema`).toBe(true);
      const props = schema as Record<string, unknown>;
      const declared = isRecord(props.properties) ? Object.keys(props.properties) : [];
      for (const name of Object.keys(target.params)) {
        expect(declared, `${target.route} passes ${name} to ${target.ref}`).toContain(name);
      }
      const required = Array.isArray(props.required) ? props.required.map(String) : [];
      for (const name of required) {
        expect(Object.keys(target.params), `${target.route} gives ${target.ref} its required ${name}`).toContain(name);
      }
    }
  });

  test('the setup bundle exposes only catalogued keys', async ({ request }) => {
    // R2, C3 (S1, the skew check): the bundle the edge serves and the catalog core installed agree
    const response = await request.fetch(`${edgeUrl}/ui/setup/ui-manifest.json`, { failOnStatusCode: false });
    test.skip(response.status() === 404, 'needs slice p2/09a: /ui/setup/ui-manifest.json answers 404');
    expect(response.status()).toBe(200);
    const manifest = (await response.json()) as unknown;
    expect(isRecord(manifest) && isRecord(manifest.exposes), 'the bundle manifest has exposes').toBe(true);
    const exposes = (manifest as { exposes: Record<string, unknown> }).exposes;
    const entries = await catalog(request);
    const placementFor: Record<string, string> = { page: 'route', action: 'record-action' };
    for (const [key, expose] of Object.entries(exposes)) {
      const kind = isRecord(expose) ? String(expose.kind) : '';
      if (kind in placementFor) {
        expect(placementsOf(entries.get(key)), `the setup bundle's ${kind} ${key}`).toContain(placementFor[kind]);
      }
    }
  });
});
