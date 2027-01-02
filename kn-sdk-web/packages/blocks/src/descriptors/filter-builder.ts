import type { ComponentDescriptor } from '@kn/sdk';
import { CONDITION } from './list-shared.ts';

/** `kn.filter-builder`: A list's filter conditions, all ANDed, with operators from each field's type. */
export const filterBuilderDescriptor: ComponentDescriptor = {
  key: 'kn.filter-builder',
  displayName: 'Filter builder',
  description:
    "A list's filter conditions, all ANDed: rows of field, operator and value, with the operators the field is served with and a control for each. A condition it cannot write is shown as it is stored, and kept until its row is changed. Controlled: it calls no record API.",
  category: 'data',
  icon: 'search',
  version: '1.2.0',
  placements: [],
  codeExport: {
    module: '@kn/blocks',
    name: 'FilterBuilder',
  },
  propsSchema: {
    type: 'object',
    properties: {
      collection: {
        type: 'string',
        title: 'Collection',
        'x-kn-ref': {
          type: 'collections',
          by: 'key',
          scope: 'tenant',
          onDelete: 'restrict',
        },
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      value: {
        type: 'array',
        title: 'Conditions',
        description: 'The complete conditions, all ANDed.',
        items: CONDITION,
        maxItems: 20,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      names: {
        type: 'boolean',
        title: 'Show stored names',
        description: "Shows the fields' stored names too, and takes stored bindings for values, for setup.",
        default: false,
        'x-kn-order': 2,
      },
    },
    additionalProperties: false,
    required: ['collection'],
  },
  events: [
    {
      name: 'change',
      description: 'The complete conditions after a change; a row still being written is left out.',
      payloadSchema: { type: 'array', items: CONDITION },
    },
  ],
  slots: [],
  testIds: {
    root: 'filter-builder',
    parts: [
      {
        id: 'filter-add',
        description: 'Adds a condition row.',
      },
      {
        id: 'filter-field-{index}',
        description: "A row's field: opens the search box and tree of fields.",
      },
      {
        id: 'filter-relative-days',
        description: 'How many days from today, when the value is a relative date.',
      },
      {
        id: 'filter-relative-mode',
        description: 'How the value is given: written out, relative to today, or whoever reads.',
      },
      {
        id: 'filter-remove-{index}',
        description: "A row's remove button.",
      },
      {
        id: 'filter-row-{index}',
        description:
          'A condition: the button labelled Field, the select labelled Operator and the control labelled Value: an input, a select, boxes to tick or a record search, by field and operator.',
      },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [
      {
        keys: 'Tab',
        action: "Moves through each row's field button, operator, value and remove button, then Add filter.",
      },
    ],
    notes:
      'The builder is a fieldset; each row is a group of three labelled controls. A boolean field or the "is empty" operator takes Yes or No, a picklist its values, a reference a record found by name.',
  },
};
