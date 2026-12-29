import type { ComponentDescriptor } from '@kn/sdk';
import { STATE_NAME } from './format-prop.ts';

/** `kn.record-form`: Creates a record, or edits one with an id, from the collection's schema with client checks and server errors per field. */
export const recordFormDescriptor: ComponentDescriptor = {
  key: 'kn.record-form',
  displayName: 'Record form',
  description:
    "Creates a record, or edits one with an id, from the collection's schema with client checks and server errors per field.",
  category: 'data',
  icon: 'pencil',
  version: '1.7.0',
  placements: ['route', 'view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  framesPage: true,
  codeExport: {
    module: '@kn/blocks',
    name: 'RecordForm',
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
      id: {
        type: 'string',
        title: 'Record id',
        description: 'The record to edit; without it the form creates one.',
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      routes: {
        type: 'object',
        title: 'Routes',
        description:
          'The names of the sibling list, detail, new and edit routes; the shell fills their `collection` and `id` parameters.',
        properties: {
          detail: {
            type: 'string',
            'x-kn-ref': {
              type: 'ui-routes',
              by: 'key',
              scope: 'tenant',
              onDelete: 'restrict',
            },
          },
          edit: {
            type: 'string',
            'x-kn-ref': {
              type: 'ui-routes',
              by: 'key',
              scope: 'tenant',
              onDelete: 'restrict',
            },
          },
          list: {
            type: 'string',
            'x-kn-ref': {
              type: 'ui-routes',
              by: 'key',
              scope: 'tenant',
              onDelete: 'restrict',
            },
          },
          'new': {
            type: 'string',
            'x-kn-ref': {
              type: 'ui-routes',
              by: 'key',
              scope: 'tenant',
              onDelete: 'restrict',
            },
          },
        },
        required: ['list'],
        additionalProperties: false,
        'x-kn-order': 2,
      },
      fieldControls: {
        type: 'object',
        title: 'Field controls',
        description:
          "Per field name: options of its control. `filter` narrows a reference's choices (field name to value, `eq`); `choicesFrom` (a LOOKUP field only) takes its choices from a named list, labelled by `choicesLabel`; `value` is the field's starting value on a create, in place of its default: it may be bound, is resolved when the create starts (a later change of the binding does not touch the form) and counts as the user's: the start does not derive over it. A field whose `derive` is not editable takes no `value`.",
        additionalProperties: {
          type: 'object',
          properties: {
            filter: {
              type: 'object',
              additionalProperties: {
                type: 'string',
                'x-kn-bindable': true,
              },
            },
            value: {
              type: ['string', 'number', 'boolean'],
              'x-kn-bindable': true,
            },
            choicesFrom: {
              type: 'string',
              description:
                "A LOOKUP field's choices from one named list of the workspace's API (kn-dev spec p9/13 R14): read once per form with `page[size]=200` and filtered as the user types, in place of searching the target collection. A stored value keeps its served label.",
              pattern: '^/api/[a-z][a-z0-9-]*$',
              maxLength: 128,
            },
            choicesLabel: {
              type: 'string',
              description: 'The attribute that labels a `choicesFrom` choice; default `name`.',
              pattern: '^[A-Za-z][A-Za-z0-9_]*$',
              maxLength: 64,
            },
          },
          additionalProperties: false,
        },
        'x-kn-order': 3,
      },
      slots: {
        type: 'boolean',
        title: 'Slot assignments',
        description: "A route asks for its area's slot assignments (the shell reads it); default false.",
        'x-kn-order': 4,
      },
      savedState: {
        type: 'string',
        title: 'Saved record entry',
        description:
          "A string state entry: each save writes the saved record's id to it before the `saved` event's actions run.",
        pattern: STATE_NAME,
        maxLength: 64,
        'x-kn-state': 'string',
        'x-kn-order': 5,
      },
      summaryFields: {
        type: 'array',
        title: 'Summary fields',
        description:
          "Up to eight fields whose live values a summary card repeats beside the form, then each draft grid's totals. Beside the fields where there is room, under them otherwise.",
        items: { type: 'string', 'x-kn-field': { of: 'record' } },
        maxItems: 8,
        uniqueItems: true,
        'x-kn-order': 6,
      },
    },
    additionalProperties: false,
    required: ['collection'],
  },
  events: [
    {
      name: 'saved',
      description:
        'The form saved a record (its own create or update answered 2xx). Wired, its actions replace the navigation to `routes.detail`; they run after the run of a `submitForm` that saved the form ends.',
      payloadSchema: {
        type: 'object',
        required: ['id', 'created'],
        additionalProperties: false,
        properties: {
          id: { type: 'string', description: "The saved record's id." },
          created: { type: 'boolean', description: 'True for a create, false for an update.' },
        },
      },
    },
  ],
  slots: [
    {
      name: 'lines',
      description:
        'Draft grids under the fields: related lists whose rows are saved with the new record in one request. A form that edits draws none.',
      multiple: true,
      accepts: ['kn.related-list'],
    },
    {
      name: 'rail',
      description:
        "A side column beside the fields, under the summary card; under the fields where there is no room. A block's `visibleWhen` reads the form's live values.",
      multiple: true,
    },
    {
      name: 'sections',
      description: 'Replaces the flat fields: record sections holding record controls.',
      multiple: true,
    },
  ],
  testIds: {
    root: 'record-form',
    parts: [
      {
        id: 'cancel-button',
        description: 'Leaves without saving.',
      },
      {
        id: 'error-message',
        description: 'The load error, with Retry.',
      },
      {
        id: 'field-{field}',
        description: "A field's control.",
      },
      {
        id: 'form-fields',
        description: 'The controls.',
      },
      {
        id: 'form-rail',
        description: 'The side column: the summary card, then the rail.',
      },
      {
        id: 'form-summary-card',
        description: 'The summary card.',
      },
      {
        id: 'form-summary-{field}',
        description: "A summary field's live value.",
      },
      {
        id: 'save-button',
        description: 'Saves the record.',
      },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [
      {
        keys: 'Tab',
        action: 'Moves through the controls in field order, then Save and Cancel.',
      },
      {
        keys: 'Enter',
        action: 'In a single-line input, submits.',
      },
    ],
    notes:
      'Every control has a visible label; its description and error are tied by aria-describedby and aria-invalid marks an error; the error summary is role="alert" with links to the fields.',
  },
};
