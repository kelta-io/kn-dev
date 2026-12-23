// The component catalog of one shell build (kn-dev spec p2/09 → kn-shell: the catalog of one
// build). It merges `@kn/ui`'s and `@kn/blocks`' generated catalogs with the shell's own
// descriptors (`src/descriptors/`) and the setup bundle's (`mfe/setup/src/descriptors/`) into
// `catalog/components.json` (and the view block contracts into each `compiled.json`): core's `components` record file, every entry sorted by `key`, in
// canonical pretty form (spec p2/08). kn-protocol copies the file and kn-core installs it.
//
// It also writes the web renderer's manifest `catalog/renderer-web.json` (kn-protocol
// `renderer-manifest.v1`, kn-dev spec ops/ui-portability R13): the keys this build draws per
// placement, read from the registries, and the `ui-menus` actions the user menu implements.
//
//   node scripts/catalog.mjs           writes catalog/components.json and catalog/renderer-web.json
//   node scripts/catalog.mjs --check   S1, S2, S4 and S5; fails when a file is stale
//
// `scripts/check-catalog.test.mjs` gives each check a failing fixture.
import { readFileSync, writeFileSync } from 'node:fs';
import { createRequire } from 'node:module';
import { dirname, join } from 'node:path';
import { fileURLToPath } from 'node:url';
import { DESCRIPTORS as SETUP_DESCRIPTORS } from '../mfe/setup/src/descriptors/index.ts';
import { DESCRIPTORS as SHELL_DESCRIPTORS } from '../src/descriptors/index.ts';

const root = join(dirname(fileURLToPath(import.meta.url)), '..');
const require = createRequire(join(root, 'package.json'));
const readJson = (file) => JSON.parse(readFileSync(file, 'utf8'));

export const CATALOG_FILE = join(root, 'catalog', 'components.json');
/** The web renderer's manifest (kn-dev spec ops/ui-portability R13). */
export const RENDERER_WEB_FILE = join(root, 'catalog', 'renderer-web.json');
/** The placement a bundle's expose kind needs (S1). */
export const PLACEMENT_OF_KIND = { page: 'route', action: 'record-action', block: 'view' };

const KEY = /^[a-z][a-z0-9-]*(\.[a-z][a-z0-9-]*)+$/;
const SEMVER = /^(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)\.(0|[1-9][0-9]*)$/;
/** component.v1 `authorPermission` (spec p2/41 R16): a permission name an author must hold. */
const PERMISSION = /^[A-Z][A-Z0-9_]*$/;
const PROP_NAME = /^[a-z][a-zA-Z0-9]*$/;
const RESERVED = new Set(['links', 'relationships']);
const PLACEMENTS = new Set(['route', 'record-action', 'view', 'slot']);
/** component.v1 `surface` and `renderers` (kn-dev spec ops/ui-portability R1, R2). */
const SURFACES = new Set(['runtime', 'authoring']);
const RENDERERS = new Set(['web', 'apple', 'android', 'desktop', 'watch']);
const DESCRIPTOR_KEYS = new Set([
  'a11y',
  'authorPermission',
  'bundle',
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
]);

/** The contracts of the setup bundle's blocks: what the runtime checks, without author-only text. */
export const BLOCK_CONTRACTS_FILE = join(root, 'mfe/setup/src/blocks/compiled.json');
/**
 * The same setup contracts for the shell's shared core (kn-dev spec p2/46 PR 3): the core admits a
 * setup view against them, and `src/**` never imports `mfe/**` (B7). Loaded in its own chunk.
 */
export const SETUP_CORE_CONTRACTS_FILE = join(root, 'src/views/setup-compiled.json');
/** The contracts of the shell's own view blocks (`src/views/shellBlocks.tsx`, kn-dev spec p6/09 C18). */
export const SHELL_BLOCK_CONTRACTS_FILE = join(root, 'src/views/compiled.json');

// `x-kn-bindable` is a validation keyword: the runtime refuses a binding where it is absent, as
// the SDK's own compiled contracts keep it. So is `x-kn-icon`: a name outside the icon set is
// `VIEW_PROP_INVALID` (kn-dev spec p8/14 R5).
const AUTHOR_ONLY = /^(?:title|description|examples|x-kn-(?!(?:bindable|icon)$).*)$/;

function compiledSchema(schema) {
  if (Array.isArray(schema)) return schema.map(compiledSchema);
  if (schema === null || typeof schema !== 'object') return schema;
  return Object.fromEntries(
    Object.entries(schema)
      .filter(([name]) => !AUTHOR_ONLY.test(name))
      .map(([name, value]) => {
        if (name === 'properties') {
          return [
            name,
            Object.fromEntries(Object.entries(value).map(([prop, inner]) => [prop, compiledSchema(inner)])),
          ];
        }
        return [name, name === 'default' || name === 'enum' || name === 'const' ? value : compiledSchema(value)];
      }),
  );
}

/**
 * The contract of one descriptor (`ViewComponentContract`): its version, its props without the
 * author-only keywords, its slots' name and multiple, its events' names. kn-core compiles a module
 * block's contract for the UI manifest by the same rule (kn-dev spec p4/08 C7); kn-protocol's
 * `component-contract-vectors.json` (vendored in `test/fixtures/`) keeps the two in step.
 */
export function blockContract(entry) {
  return {
    key: entry.key,
    version: entry.version,
    props: compiledSchema(entry.propsSchema),
    slots: entry.slots.map(({ name, multiple }) => ({ name, multiple })),
    events: entry.events.map(({ name }) => name),
  };
}

/** A platform block's contract with where it runs and who draws it (kn-dev spec ops/ui-portability R12). */
function placedContract(entry) {
  return {
    ...blockContract(entry),
    surface: entry.surface ?? null,
    renderers: entry.renderers ?? null,
    // The shared core builds each node's accessibility from it (kn-dev spec p2/46 R28).
    a11y: { pattern: entry.a11y?.pattern ?? 'none' },
    // Only a block that is a page by itself (kn-dev spec p8/35 R7), so other entries stay as they were.
    ...(entry.framesPage === true ? { framesPage: true } : {}),
  };
}

/** The contract of every block of the setup bundle, by key: an entry a view can place. */
export function blockContracts(catalog, exposes = readJson(join(root, 'mfe/setup/exposes.json'))) {
  // A block's table role (`exposes.json`), so a host can place it before its code loads.
  return catalog.records
    .filter((entry) => entry.bundle === 'setup' && entry.placements.includes('view'))
    .map((entry) => {
      const role = exposes[entry.key]?.role;
      return role === undefined ? placedContract(entry) : { ...placedContract(entry), role };
    });
}

/** The contract of every shell view block, by key: a `src/descriptors` entry a view can place. */
export function shellBlockContracts(descriptors = SHELL_DESCRIPTORS) {
  return descriptors
    .filter((entry) => entry.placements.includes('view'))
    .map(placedContract)
    .sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
}

/** Every value with object keys sorted by code point, at every level. */
export function sorted(value) {
  if (Array.isArray(value)) {
    return value.map(sorted);
  }
  if (value !== null && typeof value === 'object') {
    return Object.fromEntries(
      Object.keys(value)
        .sort((a, b) => (a < b ? -1 : a > b ? 1 : 0))
        .map((key) => [key, sorted(value[key])]),
    );
  }
  return value;
}

/** Spec p2/08's canonical pretty form: sorted keys, two-space indent, LF, one final newline. */
export function canonicalPretty(value) {
  return `${JSON.stringify(sorted(value), null, 2)}\n`;
}

/** The sources of one build: each a name and its descriptors. */
export function sources() {
  return [
    { name: '@kn/ui', descriptors: readJson(require.resolve('@kn/ui/catalog.json')) },
    { name: '@kn/blocks', descriptors: readJson(require.resolve('@kn/blocks/catalog.json')) },
    { name: 'src/descriptors', descriptors: SHELL_DESCRIPTORS },
    { name: 'mfe/setup/src/descriptors', descriptors: SETUP_DESCRIPTORS },
  ];
}

/** Merges `sources` into the record file; `problems` gets a key in two sources. */
export function merge(list, problems = [], exposes = readJson(join(root, 'mfe/setup/exposes.json'))) {
  const seen = new Map();
  for (const source of list) {
    for (const descriptor of source.descriptors) {
      const other = seen.get(descriptor.key);
      if (other !== undefined) {
        problems.push(`S1: ${descriptor.key} is described in ${other} and in ${source.name}`);
      } else {
        seen.set(descriptor.key, source.name);
      }
    }
  }
  const records = list
    .flatMap((source) => source.descriptors)
    .map((descriptor) => ({
      codeExport: null,
      description: null,
      icon: null,
      ...descriptor,
      // `bundle` is generated, never written in a descriptor (component.v1). A setup entry is
      // authoring code, drawn by the web renderer only (kn-dev spec ops/ui-portability R3, R4).
      ...(exposes[descriptor.key] === undefined ? {} : { bundle: 'setup', surface: 'authoring', renderers: ['web'] }),
    }))
    .sort((a, b) => (a.key < b.key ? -1 : a.key > b.key ? 1 : 0));
  return { collection: 'components', records };
}

function propProblems(key, schema, path, problems) {
  if (schema === null || typeof schema !== 'object') {
    return;
  }
  for (const [name, prop] of Object.entries(schema.properties ?? {})) {
    const at = path === '' ? name : `${path}.${name}`;
    if (!PROP_NAME.test(name) || RESERVED.has(name)) {
      problems.push(`S2: ${key}: prop ${at} is not a camelCase name outside links and relationships`);
    }
    propProblems(key, prop, at, problems);
  }
  for (const nested of [schema.items, schema.additionalProperties, ...(schema.anyOf ?? [])]) {
    propProblems(key, nested, `${path}[]`, problems);
  }
}

/**
 * The rules of component.v1 a merged catalog must keep (S2). The whole schema validates the
 * same file in kn-protocol's `npm run check` and in kn-core's package check P1.
 */
export function entryProblems(entry) {
  const problems = [];
  const key = String(entry.key);
  const fail = (message) => problems.push(`S2: ${key}: ${message}`);
  for (const name of Object.keys(entry)) {
    if (!DESCRIPTOR_KEYS.has(name)) fail(`${name} is not a component.v1 attribute`);
  }
  if (!KEY.test(key) || key.length > 100) fail('the key breaks the key grammar');
  if (entry.authorPermission !== undefined && !PERMISSION.test(String(entry.authorPermission))) {
    fail(`authorPermission ${String(entry.authorPermission)} is not a permission name`);
  }
  if (!SEMVER.test(String(entry.version))) fail(`version ${String(entry.version)} is not MAJOR.MINOR.PATCH`);
  const placements = Array.isArray(entry.placements) ? entry.placements : [];
  if (!Array.isArray(entry.placements) || new Set(placements).size !== placements.length) {
    fail('placements are not a list of distinct values');
  }
  for (const placement of placements) {
    if (!PLACEMENTS.has(placement)) fail(`placement ${placement} is not route, record-action or view`);
  }
  problems.push(...surfaceProblems(entry).map((message) => `S2: ${key}: ${message}`));
  const schema = entry.propsSchema;
  if (schema?.type !== 'object' || schema.additionalProperties !== false || typeof schema.properties !== 'object') {
    fail('propsSchema is not a closed object schema');
  } else {
    propProblems(key, schema, '', problems);
  }
  for (const list of ['events', 'slots']) {
    const names = (Array.isArray(entry[list]) ? entry[list] : []).map((item) => item.name);
    if (JSON.stringify(names) !== JSON.stringify([...names].sort())) fail(`${list} are not ordered by name`);
  }
  if (typeof entry.testIds !== 'object' || !Array.isArray(entry.testIds?.parts)) {
    fail('testIds has no parts');
  } else {
    for (const id of [entry.testIds.root, ...entry.testIds.parts.map((part) => part.id)]) {
      if (id !== null && !TEST_ID.test(id))
        fail(`test id ${id} is not kn-protocol's shape: at most one {placeholder}, last`);
    }
  }
  if (typeof entry.a11y?.pattern !== 'string' || !Array.isArray(entry.a11y?.keyboard)) fail('a11y is incomplete');
  return problems;
}

/**
 * kn-dev spec ops/ui-portability R1–R3: a placed entry has `surface` and `renderers`, a code-only
 * one neither; `renderers` is a unique list of known renderers holding `web`; an `authoring`
 * entry's is exactly `["web"]`; a setup-bundle entry is `authoring`.
 */
export function surfaceProblems(entry) {
  const problems = [];
  const placed = Array.isArray(entry.placements) && entry.placements.length > 0;
  const { surface, renderers } = entry;
  if (!placed) {
    if (surface !== undefined || renderers !== undefined)
      problems.push('a code-only entry has no surface or renderers');
    return problems;
  }
  if (!SURFACES.has(surface)) problems.push('a placed entry needs surface runtime or authoring');
  if (
    !Array.isArray(renderers) ||
    renderers.length === 0 ||
    new Set(renderers).size !== renderers.length ||
    renderers.some((renderer) => !RENDERERS.has(renderer)) ||
    !renderers.includes('web')
  ) {
    problems.push('renderers is not a unique list of web, apple, android, desktop, watch that holds web');
  } else if (surface === 'authoring' && (renderers.length !== 1 || renderers[0] !== 'web')) {
    problems.push('an authoring entry is drawn by web only');
  }
  if (entry.bundle === 'setup' && surface !== 'authoring') problems.push('a setup-bundle entry is authoring');
  return problems;
}

/** kn-protocol `components.v1` test id: kebab case, at most one trailing `-{placeholder}`. */
const TEST_ID = /^[a-z][a-z0-9-]*(-\{[a-z][a-zA-Z]*\})?$/;

/** The page keys of the shell's component registry (`src/router/registry.ts`). */
export function registryKeys(source = readFileSync(join(root, 'src/router/registry.ts'), 'utf8')) {
  const table = source.slice(source.indexOf('PAGE_REGISTRY'));
  return [...table.matchAll(/^\s*'([a-z][a-z0-9.-]*)':/gm)].map((match) => match[1]);
}

/** The keys of the shell's own record actions (`src/router/shellActions.ts`, kn-dev spec p3/12 C2). */
export function shellActionKeys(source = readFileSync(join(root, 'src/router/shellActions.ts'), 'utf8')) {
  const table = source.slice(source.indexOf('SHELL_RECORD_ACTIONS'));
  return [...table.matchAll(/^\s*'([a-z][a-z0-9.-]*)':/gm)].map((match) => match[1]);
}

/** The keys of the shell's own view blocks (`src/views/shellBlocks.tsx`, kn-dev spec p6/09 C18). */
export function shellBlockKeys(source = readFileSync(join(root, 'src/views/shellBlocks.tsx'), 'utf8')) {
  const table = source.slice(source.indexOf('SHELL_BLOCKS'));
  return [...table.matchAll(/^\s*'([a-z][a-z0-9.-]*)':/gm)].map((match) => match[1]);
}

/** The keys of the shell's slot components (`src/slots/slots.tsx`, kn-dev spec p2/34). */
export function slotComponentKeys(source = readFileSync(join(root, 'src/slots/slots.tsx'), 'utf8')) {
  const table = source.slice(
    source.indexOf('SLOT_COMPONENTS'),
    source.indexOf('\n};', source.indexOf('SLOT_COMPONENTS')),
  );
  return [...table.matchAll(/^\s*'([a-z][a-z0-9.-]*)':/gm)].map((match) => match[1]);
}

/**
 * The `ui-menus` actions the user menu implements (`src/chrome/UserMenu.tsx`): the keys of its
 * `actions` table and the radio groups it draws for `row.action === '…'`.
 */
export function menuActionKeys(source = readFileSync(join(root, 'src/chrome/UserMenu.tsx'), 'utf8')) {
  const start = source.indexOf('const actions');
  const table = source.slice(start, source.indexOf('\n  };', start));
  const keys = [
    ...[...table.matchAll(/^\s*'([a-z][a-z0-9.-]*)':/gm)].map((match) => match[1]),
    ...[...source.matchAll(/row\.action === '([a-z][a-z0-9.-]*)'/g)].map((match) => match[1]),
  ];
  return [...new Set(keys)].sort();
}

const byCodePoint = (a, b) => (a < b ? -1 : a > b ? 1 : 0);

/**
 * S5, the web renderer's manifest (kn-dev spec ops/ui-portability R13): what this build draws, read
 * from the registries that already exist: `@kn/blocks`' compiled view table, the shell's and the
 * setup bundle's view blocks, the route page table, the shell's and the bundle's record actions,
 * the slot table and the user menu's actions.
 */
export function webManifest({
  blocks = readJson(join(dirname(require.resolve('@kn/blocks/catalog.json')), 'src/view-runtime/compiled.json')),
  registry = registryKeys(),
  exposes = readJson(join(root, 'mfe/setup/exposes.json')),
  shellActions = shellActionKeys(),
  shellBlocks = shellBlockKeys(),
  slots = slotComponentKeys(),
  menuActions = menuActionKeys(),
} = {}) {
  const exposed = (kind) =>
    Object.entries(exposes)
      .filter(([, expose]) => expose.kind === kind)
      .map(([key]) => key);
  const list = (...lists) => [...new Set(lists.flat())].sort(byCodePoint);
  return {
    renderer: 'web',
    components: {
      'record-action': list(shellActions, exposed('action')),
      route: list(registry, exposed('page')),
      slot: list(slots),
      view: list(
        blocks.map((contract) => contract.key),
        shellBlocks,
        exposed('block'),
      ),
    },
    menuActions: list(menuActions),
  };
}

/**
 * S1: every registry key is a `route` entry; every shell record action and every exposed action is
 * a `record-action` entry; every exposed page a `route` entry; every shell view block and exposed
 * block a `view` entry; every placed entry without a code export is one of those keys.
 */
export function placementProblems(catalog, registry, exposes, shellActions = [], shellBlocks = []) {
  const problems = [];
  const byKey = new Map(catalog.records.map((entry) => [entry.key, entry]));
  const needs = new Map(registry.map((key) => [key, 'route']));
  for (const key of shellActions) {
    needs.set(key, 'record-action');
  }
  for (const key of shellBlocks) {
    needs.set(key, 'view');
  }
  for (const [key, expose] of Object.entries(exposes)) {
    const placement = PLACEMENT_OF_KIND[expose.kind];
    if (placement !== undefined) needs.set(key, placement);
  }
  for (const [key, placement] of needs) {
    const entry = byKey.get(key);
    if (entry === undefined) {
      problems.push(`S1: ${key} has no descriptor`);
    } else if (!entry.placements.includes(placement)) {
      problems.push(`S1: ${key}'s descriptor lacks the placement ${placement}`);
    }
  }
  for (const entry of catalog.records) {
    if (entry.placements.length > 0 && entry.codeExport === null && !needs.has(entry.key)) {
      problems.push(`S1: ${entry.key} is placed and loaded by key, but neither the registry nor a bundle has it`);
    }
  }
  return problems;
}

/** S4: every seeded component route names a catalog entry with the placement `route`. */
export function routeProblems(catalog, routes) {
  const byKey = new Map(catalog.records.map((entry) => [entry.key, entry]));
  return routes
    .filter((route) => route.target?.kind === 'component')
    .filter((route) => !(byKey.get(route.target.ref)?.placements ?? []).includes('route'))
    .map((route) => `S4: route ${route.name} targets ${route.target.ref}, which is no route component`);
}

/** Every catalog check over this checkout; `written` is the committed file's text. */
export function checkCatalog({ list = sources(), written = readFileSync(CATALOG_FILE, 'utf8') } = {}) {
  const problems = [];
  const catalog = merge(list, problems);
  for (const entry of catalog.records) problems.push(...entryProblems(entry));
  problems.push(
    ...placementProblems(
      catalog,
      registryKeys(),
      readJson(join(root, 'mfe/setup/exposes.json')),
      shellActionKeys(),
      shellBlockKeys(),
    ),
    ...routeProblems(catalog, readJson(join(root, 'test/fixtures/ui-routes.json')).records),
  );
  if (written !== canonicalPretty(catalog)) {
    problems.push('S2: catalog/components.json is stale: run pnpm run catalog');
  }
  if (readFileSync(BLOCK_CONTRACTS_FILE, 'utf8') !== canonicalPretty(blockContracts(catalog))) {
    problems.push('S2: mfe/setup/src/blocks/compiled.json is stale: run pnpm run catalog');
  }
  if (readFileSync(SETUP_CORE_CONTRACTS_FILE, 'utf8') !== canonicalPretty(blockContracts(catalog))) {
    problems.push('S2: src/views/setup-compiled.json is stale: run pnpm run catalog');
  }
  if (readFileSync(SHELL_BLOCK_CONTRACTS_FILE, 'utf8') !== canonicalPretty(shellBlockContracts())) {
    problems.push('S2: src/views/compiled.json is stale: run pnpm run catalog');
  }
  if (readFileSync(RENDERER_WEB_FILE, 'utf8') !== canonicalPretty(webManifest())) {
    problems.push('S5: catalog/renderer-web.json is stale: run pnpm run catalog');
  }
  return problems;
}

if (process.argv[1] === fileURLToPath(import.meta.url)) {
  if (process.argv.includes('--check')) {
    const problems = checkCatalog();
    for (const problem of problems) console.error(`catalog: ${problem}`);
    if (problems.length > 0) process.exit(1);
    console.log('catalog: S1, S2, S4 and S5 pass');
  } else {
    const catalog = merge(sources());
    writeFileSync(CATALOG_FILE, canonicalPretty(catalog));
    writeFileSync(BLOCK_CONTRACTS_FILE, canonicalPretty(blockContracts(catalog)));
    writeFileSync(SETUP_CORE_CONTRACTS_FILE, canonicalPretty(blockContracts(catalog)));
    writeFileSync(SHELL_BLOCK_CONTRACTS_FILE, canonicalPretty(shellBlockContracts()));
    writeFileSync(RENDERER_WEB_FILE, canonicalPretty(webManifest()));
    console.log(`catalog: wrote ${catalog.records.length} entries to catalog/components.json`);
  }
}
