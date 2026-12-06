// `catalog.mjs`'s checks (kn-dev spec p2/09 S1, S2, S4; ops/ui-portability R1–R4 in S2, R13 as S5): this checkout passes, and each change
// below fails its check. `pnpm run test` runs it with `node --test`.
import assert from 'node:assert/strict';
import { readFileSync } from 'node:fs';
import { describe, it } from 'node:test';
import {
  blockContract,
  blockContracts,
  canonicalPretty,
  checkCatalog,
  entryProblems,
  menuActionKeys,
  merge,
  placementProblems,
  RENDERER_WEB_FILE,
  registryKeys,
  routeProblems,
  shellActionKeys,
  shellBlockContracts,
  shellBlockKeys,
  slotComponentKeys,
  sources,
  surfaceProblems,
  webManifest,
} from './catalog.mjs';

/** A minimal valid descriptor. */
function descriptor(key, placements = [], codeExport = null) {
  return {
    key,
    displayName: key,
    category: 'pages',
    version: '1.0.0',
    placements,
    codeExport,
    propsSchema: { type: 'object', properties: {}, additionalProperties: false },
    events: [],
    slots: [],
    testIds: { root: null, parts: [] },
    a11y: { pattern: 'none', keyboard: [] },
  };
}

const catalogOf = (...entries) => merge([{ name: 'test', descriptors: entries }]);

describe('catalog', () => {
  it('this checkout passes every check', () => {
    assert.deepEqual(checkCatalog(), []);
  });

  it('S1: every registry and exposed key has a descriptor', () => {
    const catalog = catalogOf(descriptor('shell.home', ['route']), descriptor('core.act', ['route']));
    assert.deepEqual(
      placementProblems(catalog, ['shell.home', 'shell.missing'], {
        'core.act': { kind: 'action' },
        setup: { kind: 'chrome' },
      }),
      ['S1: shell.missing has no descriptor', "S1: core.act's descriptor lacks the placement record-action"],
    );
    assert.deepEqual(registryKeys("export const PAGE_REGISTRY = {\n  'kn.record-list': page(),\n  'shell.a': x,\n};"), [
      'kn.record-list',
      'shell.a',
    ]);
  });

  it('S1: every shell record action has a record-action descriptor (kn-dev spec p3/12 C2)', () => {
    const catalog = catalogOf(
      descriptor('core.approvals.submit', ['record-action']),
      descriptor('core.a.b', ['route']),
    );
    assert.deepEqual(placementProblems(catalog, [], {}, ['core.approvals.submit', 'core.a.b', 'core.a.missing']), [
      "S1: core.a.b's descriptor lacks the placement record-action",
      'S1: core.a.missing has no descriptor',
    ]);
    assert.deepEqual(
      shellActionKeys(
        "export const SHELL_RECORD_ACTIONS: X = {\n  'core.approvals.submit': approvalAction('submit'),\n  'core.x.y': a,\n};",
      ),
      ['core.approvals.submit', 'core.x.y'],
    );
  });

  it("test ids follow kn-protocol's shape", () => {
    const entry = descriptor('shell.list', ['route']);
    entry.testIds = {
      root: 'list',
      parts: [
        { id: 'row-{id}', description: '' },
        { id: 'hit-{a}-{b}', description: '' },
      ],
    };
    assert.deepEqual(
      entryProblems(entry).filter((p) => p.includes('test id')),
      ["S2: shell.list: test id hit-{a}-{b} is not kn-protocol's shape: at most one {placeholder}, last"],
    );
  });

  it("S1: a shell view block needs the view placement, and its contract is the shell's", () => {
    const catalog = catalogOf(descriptor('kn.shell-block', ['route']), descriptor('kn.placed', ['view']));
    assert.deepEqual(placementProblems(catalog, [], {}, [], ['kn.shell-block', 'kn.missing']), [
      "S1: kn.shell-block's descriptor lacks the placement view",
      'S1: kn.missing has no descriptor',
      'S1: kn.placed is placed and loaded by key, but neither the registry nor a bundle has it',
    ]);
    assert.deepEqual(
      shellBlockKeys("const SHELL_BLOCKS: X = {\n  'kn.file-input': FileInputBlock,\n  'kn.b-c': B,\n};"),
      ['kn.file-input', 'kn.b-c'],
    );
    assert.deepEqual(
      shellBlockContracts([
        descriptor('kn.z', ['view']),
        descriptor('shell.page', ['route']),
        descriptor('kn.a', ['view']),
      ]).map((contract) => contract.key),
      ['kn.a', 'kn.z'],
    );
  });

  it('S1: no orphan page or action descriptor', () => {
    const catalog = catalogOf(
      descriptor('core.gone', ['route']),
      descriptor('kn.list', ['route'], { module: '@kn/blocks', name: 'List' }),
    );
    assert.deepEqual(placementProblems(catalog, [], {}), [
      'S1: core.gone is placed and loaded by key, but neither the registry nor a bundle has it',
    ]);
  });

  it('a block expose needs the view placement and marks its entry as setup code', () => {
    const exposes = { 'core.block': { kind: 'block' } };
    const catalog = merge([{ name: 'test', descriptors: [descriptor('core.block', ['route'])] }], [], exposes);
    assert.equal(catalog.records[0].bundle, 'setup');
    assert.deepEqual(placementProblems(catalog, [], exposes), ["S1: core.block's descriptor lacks the placement view"]);
  });

  it('S1: a key in two sources fails', () => {
    const problems = [];
    merge(
      [
        { name: 'a', descriptors: [descriptor('core.x')] },
        { name: 'b', descriptors: [descriptor('core.x')] },
      ],
      problems,
    );
    assert.deepEqual(problems, ['S1: core.x is described in a and in b']);
  });

  // Kn-dev spec p2/45 C5: the setup collection wizard was renamed so the generic runtime wizard owns `kn.wizard`.
  it('kn.wizard 2.0.0 is runtime; kn.collection-wizard is authoring', () => {
    const byKey = new Map(merge(sources()).records.map((entry) => [entry.key, entry]));
    for (const key of ['kn.wizard', 'kn.wizard-step']) {
      assert.equal(byKey.get(key)?.version, '2.0.0', key);
      assert.equal(byKey.get(key)?.surface, 'runtime', key);
      assert.equal(byKey.get(key)?.bundle ?? null, null, key);
    }
    for (const key of ['kn.collection-wizard', 'kn.collection-wizard-step']) {
      assert.equal(byKey.get(key)?.version, '1.0.0', key);
      assert.equal(byKey.get(key)?.surface, 'authoring', key);
      assert.equal(byKey.get(key)?.bundle, 'setup', key);
    }
  });

  it('S2: catalog/components.json is fresh and valid', () => {
    const fresh = canonicalPretty(merge(sources()));
    assert.deepEqual(checkCatalog({ written: fresh }), []);
    assert.deepEqual(checkCatalog({ written: `${fresh} ` }), [
      'S2: catalog/components.json is stale: run pnpm run catalog',
    ]);
    const bad = {
      ...descriptor('Bad.Key'),
      version: '1.0',
      placements: ['nowhere', 'nowhere'],
      extra: true,
      propsSchema: {
        type: 'object',
        additionalProperties: false,
        properties: { links: { type: 'string' }, ok: { type: 'object', properties: { Bad: {} } } },
      },
      events: [
        { name: 'b', description: 'b', payloadSchema: null },
        { name: 'a', description: 'a', payloadSchema: null },
      ],
    };
    assert.deepEqual(entryProblems(bad), [
      'S2: Bad.Key: extra is not a component.v1 attribute',
      'S2: Bad.Key: the key breaks the key grammar',
      'S2: Bad.Key: version 1.0 is not MAJOR.MINOR.PATCH',
      'S2: Bad.Key: placements are not a list of distinct values',
      'S2: Bad.Key: placement nowhere is not route, record-action or view',
      'S2: Bad.Key: placement nowhere is not route, record-action or view',
      'S2: Bad.Key: a placed entry needs surface runtime or authoring',
      'S2: Bad.Key: renderers is not a unique list of web, apple, android, desktop, watch that holds web',
      'S2: Bad.Key: prop links is not a camelCase name outside links and relationships',
      'S2: Bad.Key: prop ok.Bad is not a camelCase name outside links and relationships',
      'S2: Bad.Key: events are not ordered by name',
    ]);
  });

  it('every setup-bundle key is authoring, every other placed key runtime with web (ops/ui-portability R4)', () => {
    const { records } = JSON.parse(readFileSync(new URL('../catalog/components.json', import.meta.url), 'utf8'));
    const placed = records.filter((entry) => entry.placements.length > 0);
    assert.ok(placed.length > 0);
    for (const entry of placed) {
      if (entry.bundle === 'setup') {
        assert.equal(entry.surface, 'authoring', entry.key);
        assert.deepEqual(entry.renderers, ['web'], entry.key);
      } else {
        assert.equal(entry.surface, 'runtime', entry.key);
        // A key the apple renderer draws adds `apple` (kn-dev spec p8/02 R16), and one the watch
        // draws adds `watch` too (p8/02 W1, W5).
        assert.ok(
          [['web'], ['web', 'apple'], ['web', 'apple', 'watch']].some(
            (renderers) => JSON.stringify(renderers) === JSON.stringify(entry.renderers),
          ),
          entry.key,
        );
      }
    }
    for (const entry of records.filter((entry) => entry.placements.length === 0)) {
      assert.equal(entry.surface, undefined, entry.key);
      assert.equal(entry.renderers, undefined, entry.key);
    }
  });

  it('S2: a setup expose is generated as authoring, drawn by web (R3)', () => {
    const exposes = { 'core.block': { kind: 'block' } };
    const [entry] = merge([{ name: 'test', descriptors: [descriptor('core.block', ['view'])] }], [], exposes).records;
    assert.equal(entry.surface, 'authoring');
    assert.deepEqual(entry.renderers, ['web']);
    assert.deepEqual(entryProblems(entry), []);
  });

  it('S2: surface and renderers follow component.v1 (R1–R3)', () => {
    const runtime = { ...descriptor('kn.a', ['view']), surface: 'runtime', renderers: ['web'] };
    assert.deepEqual(surfaceProblems(runtime), []);
    assert.deepEqual(surfaceProblems(descriptor('kn.a', ['view'])), [
      'a placed entry needs surface runtime or authoring',
      'renderers is not a unique list of web, apple, android, desktop, watch that holds web',
    ]);
    assert.deepEqual(surfaceProblems({ ...descriptor('kn.a'), surface: 'runtime', renderers: ['web'] }), [
      'a code-only entry has no surface or renderers',
    ]);
    assert.deepEqual(surfaceProblems({ ...runtime, renderers: ['apple'] }), [
      'renderers is not a unique list of web, apple, android, desktop, watch that holds web',
    ]);
    assert.deepEqual(surfaceProblems({ ...runtime, surface: 'authoring', renderers: ['web', 'apple'] }), [
      'an authoring entry is drawn by web only',
    ]);
    assert.deepEqual(surfaceProblems({ ...runtime, bundle: 'setup' }), ['a setup-bundle entry is authoring']);
    // A shell-owned setup page may be authoring without the bundle.
    assert.deepEqual(surfaceProblems({ ...runtime, surface: 'authoring' }), []);
  });

  it('renderer-web.json is current (ops/ui-portability R13, S5)', () => {
    assert.equal(readFileSync(RENDERER_WEB_FILE, 'utf8'), canonicalPretty(webManifest()));
    const manifest = webManifest({
      blocks: [{ key: 'kn.stack' }],
      registry: ['shell.view'],
      exposes: { 'core.act': { kind: 'action' }, 'kn.wizard': { kind: 'block' }, setup: { kind: 'chrome' } },
      shellActions: ['core.approvals.submit'],
      shellBlocks: ['kn.documents'],
      slots: ['kn.action-button'],
      menuActions: ['shell.sign-out'],
    });
    assert.deepEqual(manifest, {
      renderer: 'web',
      components: {
        'record-action': ['core.act', 'core.approvals.submit'],
        route: ['shell.view'],
        slot: ['kn.action-button'],
        view: ['kn.documents', 'kn.stack', 'kn.wizard'],
      },
      menuActions: ['shell.sign-out'],
    });
    assert.deepEqual(
      slotComponentKeys("const SLOT_COMPONENTS = {\n  'kn.a': x,\n  'kn.b': y,\n};\nconst other = {\n  'kn.c': z,\n};"),
      ['kn.a', 'kn.b'],
    );
    assert.deepEqual(
      menuActionKeys(
        "const actions = {\n    'shell.sign-out': x,\n    'shell.api-tokens': y,\n  };\nif (row.action === 'shell.density') {}",
      ),
      ['shell.api-tokens', 'shell.density', 'shell.sign-out'],
    );
  });

  it('S2: the file is the components record file in canonical form', () => {
    const catalog = catalogOf(descriptor('core.b'), descriptor('core.a'));
    assert.equal(catalog.collection, 'components');
    assert.deepEqual(
      catalog.records.map((entry) => entry.key),
      ['core.a', 'core.b'],
    );
    assert.equal(
      canonicalPretty({ b: [1, { d: null, c: {} }], a: [] }),
      '{\n  "a": [],\n  "b": [\n    1,\n    {\n      "c": {},\n      "d": null\n    }\n  ]\n}\n',
    );
  });

  it('a block contract keeps x-kn-bindable and drops author-only keywords', () => {
    const entry = {
      ...descriptor('kn.block', ['view']),
      bundle: 'setup',
      propsSchema: {
        type: 'object',
        properties: {
          view: { type: 'string', title: 'View', 'x-kn-bindable': true, 'x-kn-order': 0 },
          icon: { type: 'string', title: 'Icon', 'x-kn-icon': true, 'x-kn-order': 1 },
        },
        additionalProperties: false,
      },
    };
    const [contract] = blockContracts({ records: [entry] });
    assert.deepEqual(contract.props.properties.view, { type: 'string', 'x-kn-bindable': true });
    // Kn-dev spec p8/14 R5: the view check refuses a name outside the icon set.
    assert.deepEqual(contract.props.properties.icon, { type: 'string', 'x-kn-icon': true });
  });

  // Kn-dev spec p8/14 C2: every entry of the catalog (both SDK packages, the shell's and the setup
  // bundle's descriptors) names its catalog icon from the icon set.
  it('every descriptor icon is a set name', () => {
    const { names } = JSON.parse(
      readFileSync(new URL('../../kn-protocol/ui/icons/icon-names.json', import.meta.url), 'utf8'),
    );
    const valid = new Set(names);
    const { records } = JSON.parse(readFileSync(new URL('../catalog/components.json', import.meta.url), 'utf8'));
    assert.deepEqual(
      records.filter((entry) => !valid.has(entry.icon)).map((entry) => `${entry.key}: ${entry.icon}`),
      [],
    );
  });

  it('S4: every seeded component route names a route entry', () => {
    const catalog = catalogOf(descriptor('kn.list', ['route']), descriptor('kn.button'));
    assert.deepEqual(
      routeProblems(catalog, [
        { name: 'a', target: { kind: 'component', ref: 'kn.list' } },
        { name: 'b', target: { kind: 'component', ref: 'kn.button' } },
        { name: 'c', target: { kind: 'component', ref: 'kn.unknown' } },
        { name: 'd', target: { kind: 'redirect', ref: 'a' } },
      ]),
      [
        'S4: route b targets kn.button, which is no route component',
        'S4: route c targets kn.unknown, which is no route component',
      ],
    );
  });

  it("block contracts match kn-protocol's contract vectors", () => {
    const { vectors } = JSON.parse(
      readFileSync(new URL('../test/fixtures/component-contract-vectors.json', import.meta.url), 'utf8'),
    );
    assert.ok(vectors.length > 0);
    for (const vector of vectors) {
      // The placed contract adds the portability pair (kn-dev spec ops/ui-portability R12) and the
      // core's accessibility pattern (kn-dev spec p2/46 R28); the vectors are the module contract,
      // which has none of them.
      const { key, surface, renderers, a11y, ...contract } = blockContracts(
        catalogOf({ ...vector.descriptor, bundle: 'setup' }),
        {},
      )[0];
      assert.equal(key, vector.descriptor.key, vector.name);
      assert.equal(surface, vector.descriptor.surface ?? null, vector.name);
      assert.equal(renderers, vector.descriptor.renderers ?? null, vector.name);
      assert.deepEqual(a11y, { pattern: vector.descriptor.a11y?.pattern ?? 'none' }, vector.name);
      assert.deepEqual(contract, vector.contract, vector.name);
      const { key: _key, ...direct } = blockContract(vector.descriptor);
      assert.deepEqual(direct, vector.contract, vector.name);
    }
  });
});
