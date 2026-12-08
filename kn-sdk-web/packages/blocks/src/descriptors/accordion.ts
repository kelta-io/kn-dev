import type { ComponentDescriptor } from '@kn/sdk';
import { TEXT } from './layout-shared.ts';

/** `kn.accordion`: items that open and close (kn-dev spec p2/44 R15–R18). */
export const accordionDescriptor: ComponentDescriptor = {
  key: 'kn.accordion',
  displayName: 'Accordion',
  description: "Items that open and close. A closed item's content is not mounted, so it reads nothing.",
  category: 'layout',
  icon: 'list',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Accordion' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      label: { ...TEXT, title: 'Label', description: 'A group name for assistive technology.', 'x-kn-order': 0 },
      multiple: {
        type: 'boolean',
        title: 'Many open',
        description: 'Off: opening one item closes the others.',
        default: false,
        'x-kn-order': 1,
      },
      persist: {
        type: 'boolean',
        title: 'Remember',
        description: 'Store the open items per user, on every device.',
        default: false,
        'x-kn-order': 2,
      },
    },
  },
  events: [],
  slots: [
    {
      name: 'items',
      description: 'The items, each a kn.accordion-item.',
      multiple: true,
      accepts: ['kn.accordion-item'],
      'x-kn-design': 'expand-all',
    },
  ],
  testIds: {
    root: 'kn-accordion',
    parts: [
      { id: 'kn-accordion-item', description: 'An item: data-key its key, data-open true or false.' },
      { id: 'kn-accordion-trigger', description: "An item's title button." },
    ],
  },
  a11y: {
    pattern: 'accordion',
    keyboard: [
      { keys: 'Enter, Space', action: 'Open or close the item.' },
      { keys: 'Down, Up', action: 'Move between item titles.' },
      { keys: 'Home, End', action: 'Focus the first or last title.' },
    ],
    notes: 'Each title is a button in a heading, with aria-expanded; a panel is a region past none of six items.',
  },
};
