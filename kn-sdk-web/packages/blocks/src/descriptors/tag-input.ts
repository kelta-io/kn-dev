import type { ComponentDescriptor } from '@kn/sdk';
import { valueInputProps } from './value-input-props.ts';

/** `kn.tag-input`: several values as removable chips (kn-dev spec p2/45 R5, R9–R11). */
export const tagInputDescriptor: ComponentDescriptor = {
  key: 'kn.tag-input',
  displayName: 'Tags',
  description:
    'A multi-select that shows the chosen values as removable chips and writes them, in the order chosen, to a string-array view state entry or a multi-picklist or array field inside a record form.',
  category: 'data',
  icon: 'tags',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'TagInput' },
  propsSchema: {
    type: 'object',
    required: ['label'],
    additionalProperties: false,
    properties: {
      ...valueInputProps('string-array', 'MULTI_PICKLIST or ARRAY', ['MULTI_PICKLIST', 'ARRAY']),
      options: {
        type: 'array',
        title: 'Options',
        description: 'The values offered. Give options, a collection, free text, or a multi-picklist field.',
        minItems: 1,
        maxItems: 200,
        items: {
          type: 'object',
          required: ['value', 'label'],
          additionalProperties: false,
          properties: {
            value: { type: 'string', maxLength: 200 },
            label: { type: 'string', maxLength: 200, 'x-kn-bindable': true },
          },
        },
        'x-kn-order': 6,
      },
      collection: {
        type: 'string',
        title: 'Collection',
        description: "Offer this collection's records (their ids), searched by the first display field.",
        maxLength: 128,
        'x-kn-order': 7,
      },
      displayFields: {
        type: 'array',
        title: 'Display fields',
        description: "The fields a record's label joins.",
        minItems: 1,
        maxItems: 5,
        items: { type: 'string', maxLength: 128, 'x-kn-field': { of: { prop: 'collection' } } },
        'x-kn-order': 8,
      },
      free: {
        type: 'boolean',
        title: 'Free text',
        description: 'Any text of 1–100 characters, with a state entry or an ARRAY field only.',
        default: false,
        'x-kn-order': 9,
      },
      maxItems: {
        type: 'integer',
        title: 'Most values',
        description: "At most this many; the entry's own maxItems caps it too (at most 100).",
        minimum: 1,
        maximum: 100,
        'x-kn-order': 10,
      },
      placeholder: { type: 'string', title: 'Placeholder', maxLength: 200, 'x-kn-bindable': true, 'x-kn-order': 11 },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-tag-input',
    parts: [
      { id: 'kn-tag-input-chip', description: 'A chosen value: data-value is the value.' },
      { id: 'kn-tag-input-option', description: 'An offered option: data-value is the value.' },
      { id: 'kn-tag-input-sheet', description: 'The compact sheet: a dialog with a search and a checklist.' },
    ],
  },
  a11y: {
    pattern: 'combobox',
    keyboard: [
      { keys: 'ArrowDown', action: 'Opens the list and moves to the next option.' },
      { keys: 'Enter', action: 'Adds the active option (or the typed text, for free text).' },
      { keys: 'Escape', action: 'Closes the list.' },
      { keys: 'Backspace', action: 'In an empty input, moves focus to the last chip; on a chip, removes it.' },
      { keys: 'Delete', action: 'On a chip, removes it.' },
    ],
    notes:
      'A WAI-ARIA combobox with a listbox popup marked aria-multiselectable="true"; chosen options show aria-selected. Each chip has a button named "Remove <label>". Reaching the maximum says so in text; additions and removals are announced in a polite live region. At compact choosing opens a dialog with a search field and a checklist.',
  },
};
