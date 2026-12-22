import type { ComponentDescriptor } from '@kn/sdk';
import { stateEntry, TEXT } from './layout-shared.ts';

/** `kn.drawer`: a panel over the page, opened by state, action or address (kn-dev spec p8/28 R1). */
export const drawerDescriptor: ComponentDescriptor = {
  key: 'kn.drawer',
  displayName: 'Drawer',
  description:
    'A panel over the page that holds any blocks: a side panel on wide screens, a full-height sheet on a phone. It opens from an action, from a state entry such as a list selection, or from its address, and closes with its button, Escape, a click outside or Back.',
  category: 'layout',
  icon: 'layers',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'Drawer' },
  propsSchema: {
    type: 'object',
    required: ['title'],
    additionalProperties: false,
    properties: {
      title: { ...TEXT, title: 'Title', description: "The panel's title and accessible name.", 'x-kn-order': 0 },
      size: {
        type: 'string',
        title: 'Size',
        description: "The side panel's width; a phone sheet is full width.",
        enum: ['sm', 'md', 'lg'],
        default: 'md',
        'x-kn-order': 1,
      },
      openState: {
        ...stateEntry(
          'string',
          'The string state entry that opens the drawer while it is a non-empty text; closing writes null. Without it an openDialog action opens it.',
        ),
        title: 'Open state entry',
        'x-kn-order': 2,
      },
    },
  },
  events: [],
  slots: [
    { name: 'children', description: "The drawer's content: any blocks.", multiple: true },
    { name: 'footer', description: 'Buttons at the bottom.', multiple: true },
  ],
  testIds: {
    root: 'kn-drawer',
    parts: [],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [
      { keys: 'Tab', action: 'Cycles inside the drawer.' },
      { keys: 'Escape', action: 'Closes the innermost layer first, then the drawer; focus returns to the opener.' },
    ],
    notes:
      'A modal dialog (aria-modal) named by its title; focus is trapped while open and returns to the opener, or to the page heading after a deep link. A phone sheet also closes by swiping down.',
  },
};
