/** Spec p2/09 K1–K4, K6 for this package (the suite: `scripts/descriptor-suite.tsx`). */
import { join } from 'node:path';
import { beforeAll, describe, expect, it } from 'vitest';
import { describeDescriptors } from '../../../../scripts/descriptor-suite.tsx';
import manifest from '../../package.json' with { type: 'json' };
import { isIconName } from '../icon-names.ts';
import * as runtime from '../index.ts';
import { loadTestCore, loadTestReportCore } from '../testing/testCore.ts';
import { DESCRIPTORS } from './index.ts';

// A chart's story asks the shared core for its geometry, and a test has no server to fetch it from.
beforeAll(async () => {
  await Promise.all([loadTestCore(), loadTestReportCore()]);
});

describeDescriptors({
  module: '@kn/blocks',
  entry: join(import.meta.dirname, '../index.ts'),
  runtime,
  descriptors: DESCRIPTORS,
  stories: import.meta.glob<Record<string, unknown>>('../*.stories.tsx', { eager: true }),
  storySources: import.meta.glob<string>('../*.stories.tsx', { eager: true, query: '?raw', import: 'default' }),
  providerSources: Object.values(
    import.meta.glob<string>('../testing/*.tsx', { eager: true, query: '?raw', import: 'default' }),
  ),
  viewOnly: {
    'kn.record-list': {
      views: "Saved views and list modes are the shared core's list (kn-dev spec p8/34 R10).",
      view: "The view that list opens with, the shared core's too.",
      selectable: "The selection column, bar and job panel are the shared core's list (kn-dev spec p8/26 R1).",
      limit: "The home section's first rows and its View all link are the shared core's list (kn-dev spec p8/27 R3).",
      servedColumns: "Columns of what the server computes are the shared core's list (kn-dev spec p11/02 R33).",
      emptyState: "The words of a list with no record are the shared core's list (kn-dev spec p11/02 R33).",
    },
    'kn.record-form': {
      summaryFields: "The side column's summary is the shared core's form (kn-dev spec p8/36 R42).",
      rail: "The side column's own children are the shared core's form (kn-dev spec p8/36 R42).",
    },
  },
  codeOnly: {
    'kn.field-binder': {
      value: "What the surface stores, of several shapes: the caller's state.",
      fields: 'The fields of a collection not saved yet, from its draft.',
      refuse: "A function: a surface's own limit, such as what a list can sort by.",
      sample: 'A record the surface already holds, for the sample values.',
    },
    'kn.formula-editor': {
      sample: 'A record the surface already holds, for the sample values.',
      onCheck: "A function: the value editor formats the check's result.",
      fieldLabels: "What the report builder calls a data set's values, as its definition has them now.",
      problems: 'What `report-checks` says of the formula, at run time.',
      required: 'The form that draws the editor knows from its schema whether the formula is required.',
    },
    'kn.json-schema-form': {
      sample: 'A record the surface already holds, for the sample values.',
      schema: 'Setup code passes the schema it generates a form from; a view has no use for one.',
      value: "The caller's state, never metadata.",
      onChange: "The caller's state, never metadata.",
      errors: "The server's diagnostics by pointer, at run time.",
      reorderableArrays: 'The builder inspector opts into reordering the arrays in its generated form.',
      renderField: 'A function: custom controls for setup code.',
      onUnparsed: 'A function: the host does not save while a JSON text does not parse (kn-dev spec p8/43 R4).',
    },
    'kn.record-conflict-dialog': {
      copy: "The prompt's words as the shared core resolved them, from a view node's model.",
    },
    'kn.record-list': {
      extraColumns:
        "Columns a host's code adds, each a function of the record, such as the config editor's provenance.",
    },
    'kn.record-form': {
      controls: "A view host's submit and draft hooks: functions, never metadata.",
      startValues: "The values the page's URL names for a create (kn-dev spec p8/23 R12), read by the host.",
      newTitle: "A create form's heading in the host's words (kn-dev spec p8/43 R8).",
      returnTo: "The record the page's URL says a create goes back to (kn-dev spec p8/23 R12), read by the host.",
      ConflictPrompt:
        "A component: kn-shell's config editor answers a conflict as every editor does (kn-dev spec p8/45 R4).",
      onDirtyChange: "A function: kn-shell's config editor guards unsaved input with it (kn-dev spec p2/19 R14).",
    },
    'kn.record-page-provider': {
      slotActions: "The shell's resolved `detail.actions` rows.",
      tabs: "The shell's `detail.tab` rows, each with its rendered content.",
    },
    'kn.route-link': {
      query: "The list filter a core link carries, such as a related list's show all (spec p2/34 R9).",
    },
    'kn.record-section': {
      name: "The view node's id, from the runtime.",
    },
    'kn.tree': {
      onSelect:
        "A function: the shell's hierarchy frame scopes its pages by the selection; a view writes `state` instead.",
      hidden: 'Node keys a host hides at run time, such as the record a parent picker edits.',
      selectableLevels: 'The levels a host lets the user pick, such as the parent level of a Move to… dialog.',
      selected: "A host's chosen node key, kept in its own state.",
      levels: "Levels a host builds at run time, such as the field picker's one recursive level.",
    },
    'kn.tree-select': {
      'aria-describedby': "The form field's description and error ids, from its label wrapper.",
      'aria-invalid': "The form's validation state, at run time.",
    },
    'kn.blocks-provider': {
      navigation: "The shell's router: href and navigate by route name.",
      recordActions: 'Record action implementations by key: code the shell and its bundles register.',
      fallbacks: "The shell's access-denied and not-found pages, rendered in place.",
      userId: "The signed-in user's id, from the shell's session: never configuration.",
      orgNodeId: "The signed-in user's binding node, from the shell's session: never configuration.",
      realtime: "The shell's realtime registry: code the shell provides.",
      moduleRoutes: "The UI manifest's module routes for this user, from the shell's boot load.",
      files: "The host's Files port (pick, save, capture, share): code each host provides.",
      editing: "The report builder's storage, time zone and the question before leaving: code the shell provides.",
      density: "The host's density port: the user's own setting and its writer, code the shell provides.",
    },
  },
});

describe('kn.chart draws with no chart library (kn-dev spec p2/43 C8)', () => {
  // Inline SVG at the pixels of the core's `chartGeometry`: none of these, in any dependency field.
  const LIBRARIES =
    /^(recharts|d3(-.*)?|echarts.*|chart\.js|react-chartjs-2|victory.*|@nivo\/.*|@visx\/.*|plotly.*|highcharts.*|apexcharts|react-apexcharts|vega.*|uplot|@observablehq\/plot)$/;

  it('package.json has none', () => {
    const fields = ['dependencies', 'devDependencies', 'peerDependencies', 'optionalDependencies'] as const;
    const named = fields.flatMap((field) =>
      Object.keys((manifest as unknown as Record<string, Record<string, string> | undefined>)[field] ?? {}),
    );
    expect(named.filter((name) => LIBRARIES.test(name))).toEqual([]);
  });
});

// Kn-dev spec p8/14 C2: a descriptor's catalog icon is a name of the icon set.
describe('icons', () => {
  it('every descriptor icon is a set name', () => {
    expect(
      DESCRIPTORS.filter((entry) => typeof entry.icon !== 'string' || !isIconName(entry.icon)).map(
        (entry) => `${entry.key}: ${entry.icon}`,
      ),
    ).toEqual([]);
  });
});

/** Kn-dev spec p8/40 R5: a path is offered only where the server or the core reads one. */
it('hops only where a path is read', () => {
  const found: string[] = [];
  const walk = (key: string, schema: unknown, at: string): void => {
    if (typeof schema !== 'object' || schema === null) return;
    const ref = (schema as Readonly<Record<string, unknown>>)['x-kn-field'];
    if (typeof ref === 'object' && ref !== null && Number((ref as { hops?: unknown }).hops ?? 0) > 0) {
      found.push(`${key} ${at} ${(ref as { hops: number }).hops}`);
    }
    for (const [name, member] of Object.entries(schema)) {
      if (name === 'properties') {
        for (const [prop, value] of Object.entries(member as object))
          walk(key, value, at === '' ? prop : `${at}.${prop}`);
      } else if (name === 'items') walk(key, member, `${at}[]`);
      else if (Array.isArray(member)) for (const one of member) walk(key, one, at);
    }
  };
  for (const descriptor of DESCRIPTORS) walk(descriptor.key, descriptor.propsSchema, '');
  expect(found.sort()).toEqual([
    'kn.record-header highlightFields[] 2',
    'kn.record-header metaFields[] 2',
    'kn.record-header titleFields[] 2',
    'kn.record-list columnLayout[].field 1',
    'kn.record-list columns[] 1',
    'kn.related-record fields[] 1',
  ]);
});
