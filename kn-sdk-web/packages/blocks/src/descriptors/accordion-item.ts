import type { ComponentDescriptor } from '@kn/sdk';
import { CHILD_KEY, HEADING_LEVEL, TEXT } from './layout-shared.ts';

/** `kn.accordion-item`: one item of a `kn.accordion` (kn-dev spec p2/44 R15). */
export const accordionItemDescriptor: ComponentDescriptor = {
  key: 'kn.accordion-item',
  displayName: 'Accordion item',
  description: 'One item of an accordion: a title and the content it opens.',
  category: 'layout',
  icon: 'square',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'AccordionItem' },
  propsSchema: {
    type: 'object',
    required: ['key', 'title'],
    additionalProperties: false,
    properties: {
      key: { ...CHILD_KEY, 'x-kn-order': 0 },
      title: { ...TEXT, title: 'Title', 'x-kn-order': 1 },
      summary: { ...TEXT, title: 'Summary', description: 'Shown beside the title, such as a count.', 'x-kn-order': 2 },
      defaultOpen: { type: 'boolean', title: 'Open at first', default: false, 'x-kn-order': 3 },
      headingLevel: { ...HEADING_LEVEL, 'x-kn-order': 4 },
    },
  },
  events: [],
  slots: [{ name: 'children', description: "The item's content.", multiple: true }],
  testIds: { root: null, parts: [] },
  a11y: { pattern: 'accordion', keyboard: [], notes: 'Drawn by its kn.accordion.' },
};
