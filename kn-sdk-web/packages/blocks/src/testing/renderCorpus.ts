/**
 * The first render corpus (kn-dev spec p2/46 R53), recorded against today's controller. The keys
 * whose ready state needs a model or a block's own reads (`CORE_READY`) get their ready fixtures
 * from the Rust core (§7 PR 2, `runners: core`); every key has pending, error and unsupported here.
 */

import type { Json, JsonObject } from './renderCore.ts';
import {
  CATALOG,
  component,
  type Driver,
  definitionOf,
  KEYS,
  page,
  renderDocument,
  type Script,
  text,
} from './renderFixtures.ts';

/** Keys whose ready tree carries a model or a block's own reads: their ready fixtures are the Rust core's. */
export const CORE_READY: readonly string[] = [
  'kn.chart',
  'kn.data-table',
  'kn.date-range-input',
  'kn.favorite-toggle',
  'kn.html-document',
  'kn.interval-tree',
  'kn.menu-tree',
  'kn.property-list',
  'kn.record-control',
  'kn.record-detail',
  'kn.record-field',
  'kn.record-form',
  'kn.record-header',
  'kn.record-input',
  'kn.record-list',
  'kn.record-section',
  'kn.related-list',
  'kn.stat',
  'kn.tree',
  'kn.upload-button',
];

/** A valid literal props object for each key drawn ready here. */
const READY_PROPS: Readonly<Record<string, JsonObject>> = {
  'kn.action-button': { label: 'Open', route: 'acme.home' },
  'kn.button': { variant: 'secondary' },
  'kn.choice-input': {
    state: 'choice',
    label: 'Pick',
    options: [
      { value: 'a', label: 'A' },
      { value: 'b', label: 'B' },
    ],
  },
  'kn.empty-state': { title: 'Nothing here' },
  'kn.grid': {},
  'kn.module-route-button': { module: 'billing', route: 'portal', label: 'Billing', type: 'customers' },
  'kn.page': {},
  'kn.page-header': { title: 'Title' },
  'kn.section': { title: 'Section' },
  'kn.stack': { direction: 'row' },
  'kn.table': {},
  'kn.table-body': {},
  'kn.table-cell': {},
  'kn.table-head': {},
  'kn.table-header-cell': {},
  'kn.table-row': {},
  'kn.text-input': { state: 'name', label: 'Name' },
};

const STATE = {
  name: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null },
  choice: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null },
  gate: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null },
};

const query = (collection: string, extra: JsonObject = {}): JsonObject => ({
  kind: 'query',
  collection,
  select: ['name'],
  pageSize: 20,
  ...extra,
});

const rows = (...names: string[]): Json =>
  page({
    data: names.map((name, index) => ({ type: 'items', id: `i${index + 1}`, attributes: { name } })),
    meta: { page: { total: names.length } },
  });

function keyScript(key: string): Script {
  const entry = CATALOG.find((item) => item.key === key);
  if (entry === undefined) throw new Error(key);
  const major = Number(entry.version.split('.')[0]);
  const ready = READY_PROPS[key];
  const nodes: Json[] = [];
  if (ready !== undefined) {
    const slot = entry.slots.find((item) => item.name === 'children');
    nodes.push(
      component('ready', key, ready, slot === undefined ? {} : { slots: { children: [text('readyText', 'Child')] } }),
    );
  }
  nodes.push(
    component(
      'flip',
      'kn.button',
      {},
      { events: { click: ['open'] }, slots: { children: [text('flipText', 'Open')] } },
    ),
    component('pending', key, {}, { visible: { $source: 'gate', path: ['meta', 'page', 'shown'] } }),
    component('invalid', key, { zzz: 1 }),
    component('unsupported', key, {}, { version: `${major + 1}.0.0` }),
  );
  return {
    name: `keys/${key}`,
    description: `${key}: ${ready === undefined ? '' : 'ready, '}pending (its visible rule waits on a control source that a click starts), error (an unknown prop: a node-local VIEW_PROPS_INVALID) and unsupported (another major), side by side; a sibling is never affected (R26, R53).`,
    keys: [...new Set([key, 'kn.button'])],
    async run(f) {
      await f.view(
        definitionOf({
          state: STATE,
          sources: { gate: query('gates', { activation: 'control', filter: { name: { eq: { $state: 'gate' } } } }) },
          actions: { open: { kind: 'setState', name: 'gate', value: 'x' } },
          nodes,
        }),
      );
      await f.event('flip', 'click', undefined, 'the gate reads: the node waits on it');
    },
  };
}

const view = (f: Driver, parts: Parameters<typeof definitionOf>[0], options = {}) =>
  f.view(definitionOf(parts), options);

const SCRIPTS: Script[] = [
  ...KEYS.map(keyScript),

  // ---- open and admission (R37) ----
  {
    name: 'open/not-found',
    description: 'A render answered 404 is a root error VIEW_NOT_FOUND with no detail; the watch ends.',
    keys: [],
    async run(f) {
      await f.open();
      await f.ack();
      await f.status(f.http(/\/render$/), 404, 'not found');
    },
  },
  {
    name: 'open/refused-render',
    description:
      'A render whose contractVersion is not 1 fails the client check (viewRenderProblems): a root error VIEW_UNAVAILABLE.',
    keys: [],
    async run(f) {
      await f.open();
      await f.ack();
      const document = renderDocument(definitionOf({ nodes: [] })) as { data: { attributes: JsonObject } };
      document.data.attributes.contractVersion = 2;
      await f.ok(f.http(/\/render$/), document as unknown as Json, 'contractVersion 2');
    },
  },
  {
    name: 'open/ack-timeout',
    description:
      "An app view waits for its watch's ack: past ACK_TIMEOUT_MS the root is an error; a late ack still admits.",
    keys: ['kn.page-header'],
    async run(f) {
      await f.open();
      await f.fire(f.last('timer'), 'no ack in time');
      await f.ack();
      await f.ok(
        f.http(/\/render$/),
        renderDocument(definitionOf({ nodes: [component('title', 'kn.page-header', { title: 'Late' })] })),
      );
    },
  },
  {
    name: 'open/setup-area',
    description: 'A setup route reads its render at once, beside its watch, with no ack.',
    keys: ['kn.page-header'],
    async run(f) {
      await view(f, { nodes: [component('title', 'kn.page-header', { title: 'Setup' })] }, { area: 'setup' });
    },
  },
  {
    name: 'open/control-first',
    description:
      'The first tree waits for every control source to answer or fail (R37): the root stays pending, then one replace of the root starts generation 2.',
    keys: ['kn.page-header'],
    async run(f) {
      await view(f, {
        sources: { totals: query('items', { activation: 'control' }) },
        nodes: [
          component('title', 'kn.page-header', {
            title: { $source: 'totals', path: ['data', 0, 'attributes', 'name'] },
          }),
          text('count', { $source: 'totals', path: ['data', 0, 'attributes', 'name'] }),
        ],
      });
      await f.ok(f.http('/api/items'), rows('Alpha'), 'the control source answers');
    },
  },
  {
    name: 'open/state-init-before-sources',
    description:
      "A date range input's stateInit runs before any source starts (p2/43 R31): the control aggregate reads the initialized range, even under a hidden node.",
    keys: ['kn.date-range-input'],
    async run(f) {
      const entry = { schema: { type: ['string', 'null'], maxLength: 40 }, default: null };
      await view(f, {
        state: { from: entry, to: entry },
        sources: {
          events: {
            kind: 'aggregate',
            activation: 'control',
            collection: 'events',
            filter: { happenedAt: { gte: { $state: 'from' }, lt: { $state: 'to' } } },
          },
        },
        nodes: [
          component(
            'range',
            'kn.date-range-input',
            { fromState: 'from', toState: 'to', defaultPreset: '7d' },
            { visible: false },
          ),
        ],
      });
    },
  },

  // ---- bindings (R24) ----
  {
    name: 'bindings/kinds',
    description:
      'Each binding kind resolves before a renderer sees it: $route, $state, $source with a path, $message with plain-binding values. No binding reaches props.',
    keys: ['kn.page-header', 'kn.section', 'kn.empty-state'],
    manifest: { messages: { 'acme.greeting': 'Hello {name}' } },
    async run(f) {
      await view(
        f,
        {
          state: { name: { schema: { type: 'string', maxLength: 40 }, default: 'Ada' } },
          sources: { items: query('items') },
          nodes: [
            component('route', 'kn.page-header', { title: { $route: 'collection' } }),
            component('state', 'kn.section', { title: { $state: 'name' } }),
            component('message', 'kn.empty-state', {
              title: { $message: 'acme.greeting', values: { name: { $state: 'name' } } },
            }),
            text('source', { $source: 'items', path: ['data', 0, 'attributes', 'name'] }),
            text('unknownMessage', { $message: 'acme.missing' }),
          ],
        },
        { params: { collection: 'items' } },
      );
      await f.ok(f.http('/api/items'), rows('First'), 'the consumer source answers');
    },
  },
  {
    name: 'bindings/missing-pending-invalid',
    description:
      'A binding that resolves to missing drops its prop; a missing required prop is an error; a pending binding makes the node pending; a wrong-typed value is VIEW_PROPS_INVALID.',
    keys: ['kn.page-header', 'kn.section', 'kn.empty-state'],
    async run(f) {
      await view(f, {
        state: { count: { schema: { type: 'integer', minimum: 0, maximum: 1000 }, default: 3 } },
        sources: { slow: query('items') },
        nodes: [
          component('dropped', 'kn.section', { title: { $route: 'absent' } }),
          component('required', 'kn.page-header', { title: { $route: 'absent' } }),
          component('waiting', 'kn.empty-state', {
            title: { $source: 'slow', path: ['data', 0, 'attributes', 'name'] },
          }),
          component('wrongType', 'kn.section', { title: { $state: 'count' } }),
        ],
      });
    },
  },
  {
    name: 'bindings/source-failed',
    description:
      'A failed read behind a prop is VIEW_SOURCE_FAILED with Retry; a 403 is VIEW_SOURCE_DENIED. `$retry` repeats only that read.',
    keys: ['kn.page-header', 'kn.section'],
    async run(f) {
      await view(f, {
        sources: { broken: query('items'), secret: query('secrets') },
        nodes: [
          component('failed', 'kn.page-header', {
            title: { $source: 'broken', path: ['data', 0, 'attributes', 'name'] },
          }),
          component('denied', 'kn.section', { title: { $source: 'secret', path: ['data', 0, 'attributes', 'name'] } }),
        ],
      });
      await f.status(f.http('/api/items'), 500, 'a failed read');
      await f.status(f.http('/api/secrets'), 403, 'a denied read');
      await f.event('failed', '$retry', undefined, 'Retry repeats the failed read');
      await f.ok(f.http('/api/items'), rows('Back'), 'the retried read answers');
    },
  },

  // ---- visibility and dialogs (R27) ----
  {
    name: 'visibility/flips',
    description:
      'A node whose visible rule is not strictly true is absent; a state write flips it in and out; a failed visible rule is a hidden VIEW_VISIBILITY_FAILED node.',
    keys: ['kn.button', 'kn.section'],
    async run(f) {
      await view(f, {
        state: { open: { schema: { type: 'boolean' }, default: false } },
        sources: { broken: query('items', { activation: 'control' }) },
        actions: {
          toggle: { kind: 'setState', name: 'open', value: true },
          untoggle: { kind: 'setState', name: 'open', value: false },
        },
        nodes: [
          component(
            'show',
            'kn.button',
            {},
            { events: { click: ['toggle'] }, slots: { children: [text('showText', 'Show')] } },
          ),
          component(
            'hide',
            'kn.button',
            {},
            { events: { click: ['untoggle'] }, slots: { children: [text('hideText', 'Hide')] } },
          ),
          component('details', 'kn.section', { title: 'Details' }, { visible: { $state: 'open' } }),
          text('guarded', 'secret', { $source: 'broken', path: ['meta', 'page', 'shown'] }),
        ],
      });
      await f.status(f.http('/api/items'), 500, "the guard's control read fails: the first tree shows");
      await f.event('show', 'click', undefined, 'the section shows');
      await f.event('hide', 'click', undefined, 'and hides again');
    },
  },
  {
    name: 'dialogs/open-close',
    description:
      'A dialog target is present only while its dialog is open, with its resolved title; `$close` or closeDialog closes it.',
    keys: ['kn.button', 'kn.section'],
    async run(f) {
      await view(f, {
        actions: { open: { kind: 'openDialog', nodeId: 'dialog' }, close: { kind: 'closeDialog', nodeId: 'dialog' } },
        nodes: [
          component(
            'opener',
            'kn.button',
            {},
            { events: { click: ['open'] }, slots: { children: [text('openerText', 'Open')] } },
          ),
          component(
            'dialog',
            'kn.section',
            { title: 'Edit' },
            {
              slots: {
                children: [
                  component(
                    'closer',
                    'kn.button',
                    {},
                    { events: { click: ['close'] }, slots: { children: [text('closerText', 'Done')] } },
                  ),
                ],
              },
            },
          ),
        ],
      });
      await f.event('opener', 'click', undefined, 'open');
      await f.event('closer', 'click', undefined, 'closeDialog');
      await f.event('opener', 'click', undefined, 'open again');
      await f.event('dialog', '$close', undefined, 'the renderer closed it');
    },
  },

  // ---- sources (R12–R14, R41, R45) ----
  {
    name: 'sources/dependent-chain',
    description:
      'A source whose filter binds another source waits for it (topological order) and never widens its query.',
    keys: [],
    async run(f) {
      await view(f, {
        sources: {
          owner: query('owners'),
          items: query('items', { filter: { owner: { eq: { $source: 'owner', path: ['data', 0, 'id'] } } } }),
        },
        nodes: [
          text('first', { $source: 'items', path: ['data', 0, 'attributes', 'name'] }),
          text('who', { $source: 'owner', path: ['data', 0, 'attributes', 'name'] }),
        ],
      });
      await f.ok(
        f.http('/api/owners'),
        page({ data: [{ type: 'owners', id: 'o1', attributes: { name: 'Olga' } }], meta: {} }),
        'the owner answers: items reads with its id',
      );
      await f.ok(f.http('/api/items'), rows('Owned'), 'items answers');
    },
  },
  {
    name: 'sources/cancel-on-dependency',
    description:
      "A state write that moves a read's input cancels the read in flight and starts the new one; the old answer is dropped.",
    keys: ['kn.button'],
    async run(f) {
      await view(f, {
        state: { status: { schema: { type: 'string', maxLength: 40 }, default: 'open' } },
        sources: { items: query('items', { filter: { status: { eq: { $state: 'status' } } } }) },
        actions: { closed: { kind: 'setState', name: 'status', value: 'closed' } },
        nodes: [
          component(
            'switch',
            'kn.button',
            {},
            { events: { click: ['closed'] }, slots: { children: [text('switchText', 'Closed')] } },
          ),
          text('first', { $source: 'items', path: ['data', 0, 'attributes', 'name'] }),
        ],
      });
      const old = f.http('/api/items');
      await f.event('switch', 'click', undefined, 'the filter moves: cancel, then a new read');
      await f.ok(old, rows('Stale'), "the cancelled read's late answer is dropped");
      await f.ok(f.http('/api/items'), rows('Closed one'), 'the new read answers');
    },
  },
  {
    name: 'sources/dedup',
    description: 'Equal reads are shared: two sources with the same canonical read make one request (R14).',
    keys: [],
    async run(f) {
      await view(f, {
        sources: { a: query('items'), b: query('items') },
        nodes: [
          text('one', { $source: 'a', path: ['data', 0, 'attributes', 'name'] }),
          text('two', { $source: 'b', path: ['data', 0, 'attributes', 'name'] }),
        ],
      });
      await f.ok(f.http('/api/items'), rows('Shared'));
    },
  },
  {
    name: 'sources/concurrency-limit',
    description:
      'At most maxSourceConcurrency reads run per session, from a FIFO queue (R14): with a limit of 1 the second read starts when the first answers.',
    keys: [],
    async run(f) {
      await view(
        f,
        {
          sources: { a: query('alphas'), b: query('betas') },
          nodes: [
            text('one', { $source: 'a', path: ['meta', 'page', 'total'] }),
            text('two', { $source: 'b', path: ['meta', 'page', 'total'] }),
          ],
        },
        { limits: { maxSourceConcurrency: 1 } },
      );
      await f.ok(f.http('/api/alphas'), rows('A'), 'the first answers: the second starts');
      await f.ok(f.http('/api/betas'), rows('B'));
    },
  },
  {
    name: 'sources/timeout',
    description:
      'The core arms a timer at timeoutMs with every http effect (R13): when it fires first the read fails, the core cancels it, and the node shows its error.',
    keys: [],
    async run(f) {
      await view(f, {
        sources: { items: query('items') },
        nodes: [text('count', { $source: 'items', path: ['meta', 'page', 'total'] })],
      });
      const read = f.http('/api/items');
      await f.fire(f.guard(read), 'the guard fires before any answer');
      await f.ok(read, rows('Too late'), 'the late answer is dropped');
    },
  },
  {
    name: 'sources/network-failure',
    description: "A network failure is the node's error with Retry, and no stale value (R41).",
    keys: [],
    async run(f) {
      await view(f, {
        sources: { items: query('items') },
        nodes: [text('count', { $source: 'items', path: ['meta', 'page', 'total'] })],
      });
      await f.answer(f.http('/api/items'), { failure: 'network' }, 'offline');
    },
  },
  {
    name: 'sources/control-error',
    description:
      'A failed control source is a view-level error on the root with Retry (`$retry` on $root with {source}).',
    keys: [],
    async run(f) {
      await view(f, {
        sources: { totals: query('items', { activation: 'control' }) },
        nodes: [text('count', { $source: 'totals', path: ['meta', 'page', 'total'] })],
      });
      await f.status(f.http('/api/items'), 500, 'the control read fails: the first tree shows with the error');
      await f.send(
        { kind: 'event', session: 's1', generation: '2', node: '$root', name: '$retry', payload: { source: 'totals' } },
        'Retry the control source',
      );
      await f.ok(f.http('/api/items'), rows('Again'));
    },
  },
  {
    name: 'sources/module-route',
    description:
      'A module-route source reads its route of the manifest as a module GET (p4/16 G1): the path below /modules, an empty query value left out, the page size sent.',
    keys: [],
    manifest: { moduleRoutes: [{ module: 'billing', key: 'invoices', path: '/invoices/*', methods: ['GET'] }] },
    async run(f) {
      await view(f, {
        state: { filter: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null } },
        sources: {
          invoices: {
            kind: 'module-route',
            module: 'billing',
            route: 'invoices',
            params: ['c1'],
            query: { 'filter[status]': { $state: 'filter' }, sort: 'date' },
            pageSize: 10,
          },
        },
        nodes: [text('first', { $source: 'invoices', path: ['data', 0, 'id'] })],
      });
      await f.ok(
        f.http(/^\/modules\/billing/),
        page({ data: [{ type: 'invoices', id: 'inv1', attributes: {} }] }),
        'the module answers JSON:API',
      );
    },
  },

  // ---- actions (R45) ----
  {
    name: 'actions/set-state-and-toast',
    description:
      'setState writes a whole value; toast resolves its message; a toast that does not resolve to text is VIEW_ACTION_UNRESOLVED; a value that fails its schema is VIEW_STATE_INVALID; `$dismiss` clears the failure.',
    keys: ['kn.button'],
    async run(f) {
      await view(
        f,
        {
          state: { count: { schema: { type: 'integer', minimum: 0, maximum: 1000 }, default: 0 } },
          actions: {
            one: { kind: 'setState', name: 'count', value: 1 },
            bad: { kind: 'setState', name: 'count', value: { $route: 'word' } },
            saved: { kind: 'toast', message: 'Saved', severity: 'success' },
            broken: { kind: 'toast', message: { $route: 'absent' }, severity: 'info' },
          },
          nodes: [
            component(
              'ok',
              'kn.button',
              {},
              { events: { click: ['one', 'saved'] }, slots: { children: [text('okText', 'OK')] } },
            ),
            component(
              'invalid',
              'kn.button',
              {},
              { events: { click: ['bad'] }, slots: { children: [text('invalidText', 'Bad')] } },
            ),
            component(
              'unresolved',
              'kn.button',
              {},
              { events: { click: ['broken'] }, slots: { children: [text('unresolvedText', 'Broken')] } },
            ),
            text('count', { $state: 'count' }),
          ],
        },
        { params: { word: 'x' } },
      );
      await f.event('ok', 'click', undefined, 'setState then toast');
      await f.event('invalid', 'click', undefined, 'VIEW_STATE_INVALID');
      await f.event('unresolved', 'click', undefined, 'VIEW_ACTION_UNRESOLVED');
      await f.event('invalid', '$dismiss', undefined, 'Cancel clears the failure');
    },
  },
  {
    name: 'actions/navigate',
    description:
      'navigate sends string params only; a param that is not a string is VIEW_ACTION_UNRESOLVED; it names only a route the manifest lists (R44).',
    keys: ['kn.button'],
    manifest: { routes: [{ name: 'acme.records' }] },
    async run(f) {
      await view(
        f,
        {
          state: { n: { schema: { type: 'integer', minimum: 0, maximum: 1000 }, default: 1 } },
          actions: {
            go: { kind: 'navigate', routeId: 'acme.records', params: { collection: { $route: 'collection' } } },
            bad: { kind: 'navigate', routeId: 'acme.records', params: { collection: { $state: 'n' } } },
          },
          nodes: [
            component(
              'go',
              'kn.button',
              {},
              { events: { click: ['go'] }, slots: { children: [text('goText', 'Go')] } },
            ),
            component(
              'bad',
              'kn.button',
              {},
              { events: { click: ['bad'] }, slots: { children: [text('badText', 'Bad')] } },
            ),
          ],
        },
        { params: { collection: 'items' } },
      );
      await f.event('go', 'click', undefined, 'navigate');
      await f.event('bad', 'click', undefined, 'a number param');
    },
  },
  {
    name: 'actions/submit-form-unresolved',
    description: 'submitForm naming a node that is no form (here a button) is VIEW_ACTION_UNRESOLVED.',
    keys: ['kn.button'],
    async run(f) {
      await view(f, {
        actions: { submit: { kind: 'submitForm', nodeId: 'save' } },
        nodes: [
          component(
            'save',
            'kn.button',
            {},
            { events: { click: ['submit'] }, slots: { children: [text('saveText', 'Save')] } },
          ),
        ],
      });
      await f.event('save', 'click');
    },
  },
  {
    name: 'actions/invoke-module',
    description:
      'invoke with adapter module is POST /api/module-action-calls with a counter-derived idempotency key (R19); outcome output rereads every source; then the list goes on.',
    keys: ['kn.button'],
    manifest: { adapters: { module: true } },
    async run(f) {
      await view(f, {
        sources: { items: query('items') },
        actions: {
          call: {
            kind: 'invoke',
            adapter: 'module',
            operation: 'billing.sync',
            input: { collection: 'items', id: 'i1', mode: 'full' },
          },
          done: { kind: 'toast', message: 'Synced', severity: 'success' },
        },
        nodes: [
          component(
            'sync',
            'kn.button',
            {},
            { events: { click: ['call', 'done'] }, slots: { children: [text('syncText', 'Sync')] } },
          ),
          text('count', { $source: 'items', path: ['meta', 'page', 'total'] }),
        ],
      });
      await f.ok(f.http('/api/items'), rows('One'));
      await f.event('sync', 'click', undefined, 'the call; the button is busy');
      await f.event('sync', 'click', undefined, 'a second activation while it runs is ignored');
      await f.ok(
        f.http('/api/module-action-calls'),
        page({ data: { type: 'module-action-calls', id: 'c1', attributes: { outcome: 'output' } } }),
        'output: every source reads again',
      );
      await f.ok(f.http('/api/items'), rows('One', 'Two'));
    },
  },
  {
    name: 'actions/invoke-module-error',
    description:
      "A module's outcome error stops the list with the module's own copy (key, fallback, values); a 404 is VIEW_ADAPTER_UNAVAILABLE.",
    keys: ['kn.button'],
    manifest: { adapters: { module: true }, messages: { 'module.billing.errors.quota': 'Over quota' } },
    async run(f) {
      await view(f, {
        actions: {
          call: { kind: 'invoke', adapter: 'module', operation: 'billing.sync' },
          other: { kind: 'invoke', adapter: 'module', operation: 'billing.gone' },
        },
        nodes: [
          component(
            'sync',
            'kn.button',
            {},
            { events: { click: ['call'] }, slots: { children: [text('syncText', 'Sync')] } },
          ),
          component(
            'gone',
            'kn.button',
            {},
            { events: { click: ['other'] }, slots: { children: [text('goneText', 'Gone')] } },
          ),
        ],
      });
      await f.event('sync', 'click');
      await f.ok(
        f.http('/api/module-action-calls'),
        page({
          data: { type: 'module-action-calls', id: 'c1', attributes: { outcome: 'error', error: { name: 'quota' } } },
        }),
        'outcome error',
      );
      await f.event('gone', 'click');
      await f.status(f.http('/api/module-action-calls'), 404, 'no such action');
    },
  },
  {
    name: 'actions/adapter-unavailable',
    description:
      'An adapter the host did not register, or a first-party operation asked of module, fails closed with VIEW_ADAPTER_UNAVAILABLE.',
    keys: ['kn.button'],
    async run(f) {
      await view(f, {
        actions: {
          call: { kind: 'invoke', adapter: 'module', operation: 'billing.sync' },
          kn: { kind: 'invoke', adapter: 'service', operation: 'kn.print' },
        },
        nodes: [
          component(
            'sync',
            'kn.button',
            {},
            { events: { click: ['call'] }, slots: { children: [text('syncText', 'Sync')] } },
          ),
          component(
            'print',
            'kn.button',
            {},
            { events: { click: ['kn'] }, slots: { children: [text('printText', 'Print')] } },
          ),
        ],
      });
      await f.event('sync', 'click');
      await f.event('print', 'click');
    },
  },
  {
    name: 'actions/invoke-flow',
    description:
      'flow.launch reads the flow, asks (the confirm effect names it as data), then launches; a cancelled confirm ends the list quietly.',
    keys: ['kn.button'],
    manifest: { adapters: { flow: ['flow.launch'] } },
    async run(f) {
      await view(f, {
        actions: {
          launch: { kind: 'invoke', adapter: 'flow', operation: 'flow.launch', input: { flow: 'onboard', input: {} } },
          after: { kind: 'toast', message: 'Started', severity: 'success' },
        },
        nodes: [
          component(
            'run',
            'kn.button',
            {},
            { events: { click: ['launch', 'after'] }, slots: { children: [text('runText', 'Run')] } },
          ),
        ],
      });
      await f.event('run', 'click', undefined, 'the flow is read first');
      await f.ok(
        f.http('/api/flows'),
        page({ data: [{ type: 'flows', id: 'f1', attributes: { displayName: 'Onboard' } }] }),
        'then the question',
      );
      await f.answer(f.last('confirm'), { confirmed: true }, 'yes');
      await f.answer(
        f.http('/api/flow-runs'),
        {
          status: 201,
          headers: { 'Content-Type': 'application/vnd.api+json' },
          body: page({ data: { type: 'flow-runs', id: 'r1', attributes: {} } }),
        },
        'launched: the list goes on',
      );
      await f.event('run', 'click', undefined, 'again');
      await f.ok(
        f.http('/api/flows'),
        page({ data: [{ type: 'flows', id: 'f1', attributes: { displayName: 'Onboard' } }] }),
      );
      await f.answer(f.last('confirm'), { confirmed: false }, 'no: the list ends with no failure');
    },
  },
  {
    name: 'actions/retry-at-index',
    description:
      'A failed flow launch is VIEW_ACTION_FAILED, retryable: `$retry` runs the failed action again, then the rest of the event.',
    keys: ['kn.button'],
    manifest: { adapters: { flow: ['flow.launch'] } },
    async run(f) {
      await view(f, {
        state: { done: { schema: { type: 'boolean' }, default: false } },
        actions: {
          first: { kind: 'setState', name: 'done', value: false },
          launch: { kind: 'invoke', adapter: 'flow', operation: 'flow.launch', input: { flow: 'onboard', input: {} } },
          last: { kind: 'setState', name: 'done', value: true },
        },
        nodes: [
          component(
            'run',
            'kn.button',
            {},
            { events: { click: ['first', 'launch', 'last'] }, slots: { children: [text('runText', 'Run')] } },
          ),
          text('done', { $state: 'done' }),
        ],
      });
      await f.event('run', 'click');
      await f.status(f.http('/api/flows'), 500, 'the read fails: a retryable failure');
      await f.event('run', '$retry', undefined, 'Retry: the launch again, not the first action');
      await f.ok(
        f.http('/api/flows'),
        page({ data: [{ type: 'flows', id: 'f1', attributes: { displayName: 'Onboard' } }] }),
      );
      await f.answer(f.last('confirm'), { confirmed: true });
      await f.answer(
        f.http('/api/flow-runs'),
        { status: 201, headers: {}, body: page({ data: { type: 'flow-runs', id: 'r1', attributes: {} } }) },
        'then the last action',
      );
    },
  },
  {
    name: 'actions/preview-inert',
    description:
      "In a preview session navigate and invoke do not run: each is the effect inert (p2/35 R15); local state still writes. (submitForm needs a record form, whose model is the Rust core's: core-only.)",
    keys: ['kn.button'],
    manifest: { adapters: { module: true } },
    async run(f) {
      await view(
        f,
        {
          state: { n: { schema: { type: 'integer', minimum: 0, maximum: 1000 }, default: 0 } },
          actions: {
            go: { kind: 'navigate', routeId: 'acme.home' },
            call: { kind: 'invoke', adapter: 'module', operation: 'billing.sync' },
            count: { kind: 'setState', name: 'n', value: 1 },
          },
          nodes: [
            component(
              'all',
              'kn.button',
              {},
              { events: { click: ['go', 'call', 'count'] }, slots: { children: [text('allText', 'All')] } },
            ),
            text('n', { $state: 'n' }),
          ],
        },
        { preview: true },
      );
      await f.event('all', 'click');
    },
  },

  // ---- events (R29) ----
  {
    name: 'events/dropped',
    description:
      'An event of an older generation, of a node not in the tree, or of an event the node does not wire is dropped: no patch, no effect.',
    keys: ['kn.button'],
    async run(f) {
      await view(f, {
        actions: { go: { kind: 'toast', message: 'Hi', severity: 'info' } },
        nodes: [
          component(
            'hello',
            'kn.button',
            {},
            { events: { click: ['go'] }, slots: { children: [text('helloText', 'Hi')] } },
          ),
        ],
      });
      await f.event('hello', 'click', undefined, 'stale generation', '1');
      await f.event('nobody', 'click', undefined, 'unknown node');
      await f.event('hello', 'hover', undefined, 'an event it does not wire');
      await f.event('hello', 'click', undefined, 'the real one');
    },
  },
  {
    name: 'events/state-input',
    description:
      "A view input's change writes its state entry; dependent sources read again with the new value; the input's model carries the value.",
    keys: ['kn.text-input'],
    async run(f) {
      await view(f, {
        state: { name: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null } },
        sources: { items: query('items', { filter: { name: { icontains: { $state: 'name' } } } }) },
        nodes: [
          component('search', 'kn.text-input', { state: 'name', label: 'Search' }),
          text('count', { $source: 'items', path: ['meta', 'page', 'total'] }),
        ],
      });
      await f.event('search', 'change', { value: 'ab' }, 'the read starts once the input has a value');
      await f.ok(f.http('/api/items'), rows('Abba'));
      await f.event('search', 'change', { value: 'x'.repeat(41) }, 'a value past maxLength is not written');
    },
  },

  // ---- lifecycle (R40, R42, R43) ----
  {
    name: 'lifecycle/close',
    description:
      'close cancels every pending effect of the session, sends view.unsubscribe and drops late answers (R42).',
    keys: [],
    async run(f) {
      await view(f, {
        sources: { items: query('items') },
        nodes: [text('count', { $source: 'items', path: ['meta', 'page', 'total'] })],
      });
      const read = f.http('/api/items');
      await f.send({ kind: 'close', session: 's1' }, 'close');
      await f.ok(read, rows('Late'), 'a late answer is dropped');
    },
  },
  {
    name: 'auth/unauthorized',
    description: 'An answered 401 ends every session and emits signedOut; nothing is retried (R43).',
    keys: [],
    async run(f) {
      await view(f, {
        sources: { a: query('alphas'), b: query('betas') },
        nodes: [text('one', { $source: 'a', path: ['meta'] }), text('two', { $source: 'b', path: ['meta'] })],
      });
      await f.status(f.http('/api/alphas'), 401, '401');
    },
  },
  {
    name: 'realtime/invalidated',
    description:
      'view.invalidated closes the gate: the watch retires, reads cancel, the tree clears under a new generation, then a fresh watch and render (R40). There is no last-good tree.',
    keys: ['kn.page-header'],
    async run(f) {
      await view(f, {
        sources: { items: query('items') },
        nodes: [
          component('title', 'kn.page-header', { title: 'Before' }),
          text('count', { $source: 'items', path: ['meta', 'page', 'total'] }),
        ],
      });
      const subscribe = f.last('realtime.send', (effect) => (effect.frame as JsonObject).type === 'view.subscribe');
      const read = f.http('/api/items');
      await f.send(
        {
          kind: 'realtime',
          frame: {
            type: 'view.invalidated',
            subscriptionId: (subscribe.frame as JsonObject).subscriptionId as string,
            watchGeneration: '0190a0c0-0000-7000-8000-0000000000aa',
            sequence: '2',
            reason: 'refresh',
          },
        },
        'invalidated',
      );
      await f.ok(read, rows('Late'), "the old read's answer is dropped");
      await f.ack();
      await f.ok(
        f.http(/\/render$/),
        renderDocument(definitionOf({ nodes: [component('title', 'kn.page-header', { title: 'After' })] })),
        'the fresh render',
      );
    },
  },
  {
    name: 'realtime/denied',
    description: 'view.denied unmounts at once: a root VIEW_NOT_FOUND under a new generation.',
    keys: ['kn.page-header'],
    async run(f) {
      await view(f, { nodes: [component('title', 'kn.page-header', { title: 'Before' })] });
      const subscribe = f.last('realtime.send', (effect) => (effect.frame as JsonObject).type === 'view.subscribe');
      await f.send(
        {
          kind: 'realtime',
          frame: {
            type: 'view.denied',
            subscriptionId: (subscribe.frame as JsonObject).subscriptionId as string,
            watchGeneration: '0190a0c0-0000-7000-8000-0000000000aa',
            sequence: '2',
            code: 'VIEW_NOT_FOUND',
          },
        },
        'denied',
      );
    },
  },
];

export const RENDER_SCRIPTS: readonly Script[] = SCRIPTS;
