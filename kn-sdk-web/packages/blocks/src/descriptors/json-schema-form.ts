import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.json-schema-form`: A form generated from a JSON Schema, for setup code (specs p2/19, p2/35). */
export const jsonSchemaFormDescriptor: ComponentDescriptor = {
  key: 'kn.json-schema-form',
  displayName: 'JSON Schema form',
  description: 'A form generated from a JSON Schema and the x-kn vocabulary; the server stays the validator.',
  category: 'data',
  icon: 'list',
  version: '1.3.0',
  placements: [],
  codeExport: {
    module: '@kn/blocks',
    name: 'JsonSchemaForm',
  },
  propsSchema: {
    type: 'object',
    properties: {
      idPrefix: {
        type: 'string',
        title: 'Id prefix',
        'x-kn-order': 0,
      },
      disabled: {
        type: 'boolean',
        title: 'Disabled',
        'x-kn-order': 1,
      },
      formula: {
        type: 'object',
        title: 'Collection a formula widget checks against',
        'x-kn-order': 2,
      },
      collection: {
        type: 'string',
        title: 'Collection whose fields the field-names and field-map widgets list',
        description: 'A widget with x-kn-collection-from lists the collection its sibling member names instead.',
        'x-kn-order': 3,
      },
      record: {
        type: 'string',
        title: 'Collection of the enclosing record',
        description: 'Whose fields a value marked x-kn-field "record", or x-kn-ref within "self", names.',
        'x-kn-order': 4,
      },
      sources: {
        type: 'object',
        title: 'Data sources',
        description: 'The data sources of the view, whose collections a value may name fields of.',
        'x-kn-order': 5,
      },
      attributes: {
        type: 'object',
        title: 'Other attributes',
        description: "A config item's other attributes, which a reference within an attribute names.",
        'x-kn-order': 6,
      },
    },
    required: ['idPrefix'],
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: null,
    parts: [
      { id: 'field-binder', description: 'A value that names a field, or the field-map button that adds one.' },
      { id: 'field-binder-chip', description: "A field binder's chosen field, or the button that chooses one." },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'Every control is labelled by its schema title; errors are tied by aria-describedby.',
  },
};
