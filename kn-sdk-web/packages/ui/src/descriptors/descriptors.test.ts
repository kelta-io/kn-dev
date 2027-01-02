/** Spec p2/09 K1–K4, K6 for this package (the suite: `scripts/descriptor-suite.tsx`). */
import { join } from 'node:path';
import { describe, expect, it } from 'vitest';
import { describeDescriptors } from '../../../../scripts/descriptor-suite.tsx';
import iconSet from '../icon-set.json' with { type: 'json' };
import * as runtime from '../index.ts';
import { DESCRIPTORS } from './index.ts';

describeDescriptors({
  module: '@kn/ui',
  entry: join(import.meta.dirname, '../index.ts'),
  runtime,
  descriptors: DESCRIPTORS,
  stories: import.meta.glob<Record<string, unknown>>('../*.stories.tsx', { eager: true }),
  storySources: import.meta.glob<string>('../*.stories.tsx', { eager: true, query: '?raw', import: 'default' }),
  providerSources: [],
  codeOnly: {
    'kn.combobox': { search: 'The options for a query: a data source, set by the code that renders it.' },
    'kn.dialog': {
      presentation:
        "The view renderer's drawer (kn-dev spec p8/28 R21): the core's choice for a `kn.drawer` node, never metadata.",
      size: "A drawer's width, the `kn.drawer` block's prop (the `kn.drawer` descriptor owns it).",
      sheet: "A drawer at compact, the viewport's size class: the renderer's choice, never metadata.",
    },
    'kn.field': {
      labelHidden:
        "A line grid cell's control (kn-dev spec p8/15 R24): its column header names it, so the label is read, not shown; the grid's choice, never metadata.",
    },
    'kn.popover': {
      anchor:
        "A hover or focus preview's anchor (kn-dev spec p8/29 R12): the related-record block's behavior, never metadata.",
      label: "The preview's accessible name: the block names it by its display value.",
      contentProps: "The preview's pointer and focus handlers: code, never metadata.",
      contentRef: "The preview's element, for the block's focus moves: code, never metadata.",
    },
    'kn.menu': {
      onOpenChange:
        'Tells the code that renders it when it opens (kn-dev spec p8/45 R14): a menu in each row of a long list makes its items only then.',
    },
    'kn.page-header': {
      badge: "A record's status badge beside the heading, drawn by the record header: React content, never metadata.",
    },
    'kn.tab-list': { wrap: "The shell's layout choice for a host with many tabs, never metadata." },
  },
});

// Kn-dev spec p8/14 C2: a descriptor's catalog icon is a name of the icon set.
describe('icons', () => {
  it('every descriptor icon is a set name', () => {
    const names = new Set([...iconSet.icons.map((icon) => icon.name), ...Object.keys(iconSet.aliases)]);
    expect(
      DESCRIPTORS.filter((entry) => typeof entry.icon !== 'string' || !names.has(entry.icon)).map(
        (entry) => `${entry.key}: ${entry.icon}`,
      ),
    ).toEqual([]);
  });
});
