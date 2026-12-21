import { describe, expect, it } from 'vitest';
import { catalogProblems, isAuthoring, portabilityProblems, sourceInputs, structureProblems } from './check.ts';
import { createViewRegistry } from './registry.tsx';

const registry = createViewRegistry();
const contractOf = (key: string) => registry.get(key);

function definition(actions: Readonly<Record<string, unknown>>, nodes: readonly unknown[] = []): unknown {
  return { schemaVersion: 1, state: {}, sources: {}, actions, nodes };
}

function launch(input: unknown): Readonly<Record<string, unknown>> {
  return { kind: 'invoke', adapter: 'flow', operation: 'flow.launch', input };
}

describe('flow.launch (kn-dev spec p3/12 C13)', () => {
  it('flow.launch needs a literal flow', () => {
    const at = { code: 'VIEW_ACTION_INVALID', pointer: '/actions/run/input/flow' };
    // A literal flow, with the record bound from the route: valid.
    expect(
      structureProblems(
        definition({
          run: launch({ flow: 'close_claim', collection: { $route: 'collection' }, id: { $route: 'id' } }),
        }),
      ),
    ).toEqual([]);
    // A bound flow is invalid, reported once, at the input.
    expect(structureProblems(definition({ run: launch({ flow: { $route: 'flow' } }) }))).toEqual([at]);
    expect(structureProblems(definition({ run: launch({ flow: { $state: 'chosen' } }) }))).toEqual([at]);
    // A missing, empty or non-string flow, or no input at all.
    expect(structureProblems(definition({ run: launch({}) }))).toEqual([at]);
    expect(structureProblems(definition({ run: launch({ flow: '' }) }))).toEqual([at]);
    expect(structureProblems(definition({ run: launch({ flow: 3 }) }))).toEqual([at]);
    expect(
      structureProblems(definition({ run: { kind: 'invoke', adapter: 'flow', operation: 'flow.launch' } })),
    ).toEqual([at]);
    // Another operation's input may bind anything its adapter takes.
    expect(
      structureProblems(
        definition({
          run: { kind: 'invoke', adapter: 'module', operation: 'demo.run', input: { flow: { $route: 'x' } } },
        }),
      ),
    ).toEqual([]);
  });
});

describe('the user token (kn-dev spec p3/12 D4)', () => {
  const list = (props: Readonly<Record<string, unknown>>) => ({
    kind: 'component',
    id: 'list',
    type: 'kn.record-list',
    componentVersion: '1.5.0',
    props: { collection: 'tasks', routes: { list: 'core.list', detail: 'core.detail' }, ...props },
    slots: {},
    events: {},
  });

  it('is a literal a fixed filter value takes, and no binding anywhere', () => {
    const mine = list({ fixedFilters: [{ field: 'approver', op: 'eq', value: { $user: 'id' } }] });
    expect(structureProblems(definition({}, [mine]))).toEqual([]);
    expect(catalogProblems(definition({}, [mine]), contractOf)).toEqual([]);
    // A string prop does not take an object.
    const titled = list({ title: { $user: 'id' } });
    expect(structureProblems(definition({}, [titled]))).toEqual([]);
    expect(catalogProblems(definition({}, [titled]), contractOf)).toEqual([
      { code: 'VIEW_PROP_INVALID', pointer: '/nodes/0/props/title' },
    ]);
    // Any other member makes it an unknown binding.
    const other = list({ fixedFilters: [{ field: 'approver', op: 'eq', value: { $user: 'email' } }] });
    expect(structureProblems(definition({}, [other]))).toEqual([
      { code: 'VIEW_BINDING_UNKNOWN', pointer: '/nodes/0/props/fixedFilters/0/value' },
    ]);
    // Outside a component's props it is a binding of no known kind.
    expect(structureProblems(definition({ run: launch({ flow: 'f', input: { $user: 'id' } }) }))).toEqual([
      { code: 'VIEW_BINDING_UNKNOWN', pointer: '/actions/run/input/input' },
    ]);
  });
});

describe('portability (kn-dev spec ops/ui-portability R6, R8, R9, R12)', () => {
  const registry = createViewRegistry();
  const node = (type: string) => ({
    kind: 'component',
    id: 'block',
    type,
    componentVersion: registry.get(type)?.version ?? '1.0.0',
    props: {},
    slots: {},
    events: {},
  });
  const view = (type: string) => ({ schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [node(type)] });
  const contractOf = (key: string) => registry.get(key);

  it('the compiled table carries surface and renderers', () => {
    for (const entry of registry.values()) {
      expect(entry.surface, entry.key).toBe('runtime');
      // Every key is web's; a key the apple renderer draws adds `apple` (kn-dev spec p8/02 R16),
      // and one the watch draws adds `watch` (p8/02 W5).
      expect([['web'], ['web', 'apple'], ['web', 'apple', 'watch']], entry.key).toContainEqual(entry.renderers);
    }
  });

  it('renderer missing mirrors the server', () => {
    const required = { area: 'app' as const, requiredRenderers: ['web', 'apple'] };
    // Every `@kn/blocks` key is drawn by apple too (kn-dev spec p8/02 R16), so a web-only
    // contract is `kn.stat`'s with `apple` taken away.
    const webOnly = (key: string) => {
      const entry = registry.get(key);
      return entry === undefined || key !== 'kn.stat' ? entry : { ...entry, renderers: ['web'] as const };
    };
    expect(portabilityProblems(view('kn.stat'), webOnly, required)).toEqual([
      { code: 'VIEW_RENDERER_MISSING', pointer: '/nodes/0' },
    ]);
    expect(portabilityProblems(view('kn.section'), contractOf, required)).toEqual([]);
    expect(portabilityProblems(view('kn.stat'), contractOf, required)).toEqual([]);
    expect(portabilityProblems(view('kn.stat'), webOnly, { ...required, requiredRenderers: ['web'] })).toEqual([]);
    expect(portabilityProblems(view('kn.stat'), webOnly, { ...required, area: 'setup' })).toEqual([]);
  });

  it('an authoring contract is setup code, and only that, outside setup', () => {
    const section = registry.get('kn.section');
    if (section === undefined) throw new Error('kn.section is in the compiled table');
    const authoring = { ...section, surface: 'authoring' as const };
    const of = () => authoring;
    expect(
      portabilityProblems(view('kn.section'), of, { area: 'portal', requiredRenderers: ['web', 'apple'] }),
    ).toEqual([{ code: 'VIEW_SETUP_CODE', pointer: '/nodes/0' }]);
    expect(isAuthoring(authoring)).toBe(true);
    expect(isAuthoring({ ...authoring, surface: null, bundle: 'setup' })).toBe(true);
    expect(isAuthoring({ ...authoring, surface: 'runtime', bundle: 'setup' })).toBe(false);
  });
});

describe('the metric source (kn-dev spec p8/09 R18)', () => {
  const view = (source: unknown): unknown => ({
    schemaVersion: 1,
    state: { preset: { schema: { type: ['string', 'null'], maxLength: 40 }, default: null } },
    sources: { m: source },
    actions: {},
    nodes: [],
  });

  it("a metric source's shape is checked", () => {
    // A well-formed source passes, whatever the tenant's metrics: the server checks the name and
    // the dimensions.
    expect(
      structureProblems(
        view({
          kind: 'metric',
          metric: 'closed-tickets',
          rangePreset: { $state: 'preset' },
          timeBucket: 'week',
          groupBy: ['region'],
          filter: { owner: { eq: 'me' } },
          compareTo: 'previous-year',
        }),
      ),
    ).toEqual([]);
    const problems = structureProblems(
      view({
        kind: 'metric',
        metric: 'Open Tickets',
        rangeFrom: 3,
        timeBucket: 'fortnight',
        groupBy: ['team', 'team'],
        compareTo: 'last-week',
        sumOf: ['amount'],
        filter: { status: {} },
      }),
    );
    for (const member of ['metric', 'rangeFrom', 'timeBucket', 'groupBy', 'compareTo', 'sumOf', 'filter/status']) {
      expect(problems).toContainEqual({ code: 'VIEW_SOURCE_INVALID', pointer: `/sources/m/${member}` });
    }
    // Its range, bucket and filter values are the bindable inputs.
    expect(
      sourceInputs({
        kind: 'metric',
        metric: 'open-tickets',
        rangeTo: { $state: 'to' },
        timeBucket: 'day',
        filter: { team: { eq: { $route: 'team' } } },
        compareTo: 'previous',
      }).map(({ pointer }) => pointer),
    ).toEqual(['/filter/team/eq', '/rangeTo', '/timeBucket']);
  });
});

describe('a value format prop (kn-dev spec p8/14 R16)', () => {
  const stat = (format: unknown) => ({
    kind: 'component',
    id: 'tile',
    type: 'kn.stat',
    componentVersion: '1.3.0',
    props: { label: 'Total', value: 1, format },
    slots: {},
    events: {},
  });
  const field = (display: unknown) => ({
    kind: 'component',
    id: 'amount',
    type: 'kn.record-field',
    componentVersion: '1.2.0',
    props: { field: 'amount', display },
    slots: {},
    events: {},
  });
  const problems = (node: unknown) =>
    catalogProblems(definition({}, [node]), contractOf).filter((problem) => problem.code === 'VIEW_PROP_INVALID');
  const at = (pointer: string) => [{ code: 'VIEW_PROP_INVALID', pointer }];

  it('takes the members that fit its kind', () => {
    expect(problems(stat({ kind: 'currency', currency: 'EUR', accounting: true, notation: 'compact' }))).toEqual([]);
    expect(problems(stat({ kind: 'unit', unit: 'kilogram', unitDisplay: 'long', digits: 1 }))).toEqual([]);
    expect(problems(stat({ kind: 'duration', unit: 's' }))).toEqual([]);
    expect(problems(stat({ kind: 'date', dateForm: 'monthDay', age: false }))).toEqual([]);
    expect(problems(field({ format: { kind: 'percent', scale: 'points', minDigits: 1, digits: 2 } }))).toEqual([]);
  });

  it('refuses a member of another kind at the member', () => {
    expect(problems(stat({ kind: 'integer', currencyDisplay: 'code' }))).toEqual(
      at('/nodes/0/props/format/currencyDisplay'),
    );
    expect(problems(stat({ kind: 'text', digits: 2 }))).toEqual(at('/nodes/0/props/format/digits'));
    expect(problems(field({ format: { kind: 'currency', dateForm: 'full' } }))).toEqual(
      at('/nodes/0/props/display/format/dateForm'),
    );
  });

  it('refuses minDigits above digits, a unit not of its kind and a date at a time', () => {
    expect(problems(stat({ kind: 'percent', digits: 1, minDigits: 2 }))).toEqual(at('/nodes/0/props/format/minDigits'));
    expect(problems(stat({ kind: 'unit', unit: 'furlong' }))).toEqual(at('/nodes/0/props/format/unit'));
    expect(problems(stat({ kind: 'unit' }))).toEqual(at('/nodes/0/props/format/unit'));
    expect(problems(stat({ kind: 'duration', unit: 'kilogram' }))).toEqual(at('/nodes/0/props/format/unit'));
    expect(problems(stat({ kind: 'date', dateForm: 'time' }))).toEqual(at('/nodes/0/props/format/dateForm'));
  });
});

describe('visibleWhen (kn-dev spec p8/24 R1, R3)', () => {
  const section = (more: Readonly<Record<string, unknown>>) => ({
    kind: 'component',
    id: 'more',
    type: 'kn.record-section',
    componentVersion: '1.0.0',
    props: {},
    slots: {},
    events: {},
    ...more,
  });
  const block = (type: string, collection: unknown, child: unknown) => ({
    kind: 'component',
    id: 'block',
    type,
    componentVersion: '1.0.0',
    props: { collection },
    slots: { children: [child] },
    events: {},
  });
  const scope = (nodes: readonly unknown[]) =>
    catalogProblems(definition({}, nodes), contractOf).filter((problem) => problem.code === 'VIEW_WHEN_SCOPE');

  it('takes a condition under a record block that names its collection', () => {
    const when = section({ visibleWhen: "status = 'open'" });
    for (const type of ['kn.record-detail', 'kn.record-form']) {
      const nodes = [block(type, 'tickets', when)];
      expect(structureProblems(definition({}, nodes))).toEqual([]);
      expect(scope(nodes)).toEqual([]);
    }
  });

  it('refuses one anywhere else, and one that is not text', () => {
    const when = section({ visibleWhen: 'true' });
    expect(scope([when])).toEqual([{ code: 'VIEW_WHEN_SCOPE', pointer: '/nodes/0/visibleWhen' }]);
    expect(scope([block('kn.record-detail', { $route: 'collection' }, when)])).toEqual([
      { code: 'VIEW_WHEN_SCOPE', pointer: '/nodes/0/slots/children/0/visibleWhen' },
    ]);
    expect(structureProblems(definition({}, [section({ visibleWhen: ' ' })]))).toEqual([
      { code: 'VIEW_INVALID', pointer: '/nodes/0/visibleWhen' },
    ]);
  });
});
