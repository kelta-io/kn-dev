import type { ComponentDescriptor, ComponentDescriptorProp } from '@kn/sdk';
import { VALUE_FORMAT } from './format-prop.ts';

/** A path into a row, as a source binding's. */
const PATH: ComponentDescriptorProp = {
  type: 'array',
  minItems: 1,
  maxItems: 16,
  items: { type: ['string', 'integer'] },
};

const SOURCE_NAME = '^[a-z][A-Za-z0-9]*$';

/** `kn.data-table`: A table of any source's rows (kn-dev spec p4/16 G2). */
export const dataTableDescriptor: ComponentDescriptor = {
  key: 'kn.data-table',
  displayName: 'Data table',
  description:
    "A table of a view source's rows, a query or a module route: columns are a label, a path into the row and a format. Load more follows the source's next page; a row can open a page, call a module route or save a module route's file.",
  category: 'data',
  icon: 'table',
  version: '1.4.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'DataTable' },
  propsSchema: {
    type: 'object',
    required: ['source', 'columns'],
    additionalProperties: false,
    properties: {
      source: {
        type: 'string',
        title: 'Source',
        description: "A source of the view; its result's data list is the rows.",
        pattern: SOURCE_NAME,
        maxLength: 64,
        'x-kn-source': true,
        'x-kn-order': 0,
      },
      columns: {
        type: 'array',
        title: 'Columns',
        minItems: 1,
        maxItems: 20,
        items: {
          type: 'object',
          required: ['label', 'path'],
          additionalProperties: false,
          properties: {
            label: { type: 'string', title: 'Label', maxLength: 200, 'x-kn-bindable': true },
            path: { ...PATH, title: 'Path', description: 'The value: a path into the row, as a source binding.' },
            format: {
              title: 'Format',
              default: 'text',
              description:
                "A cell format name, or a value format (kn-dev spec p8/14 R24). duration reads milliseconds; bytes shows decimal units; status shows a badge; reference shows a relationship's label (path ['relationships', field], the field in the source's include).",
              anyOf: [
                { type: 'string', enum: ['text', 'number', 'duration', 'datetime', 'bytes', 'status', 'reference'] },
                VALUE_FORMAT,
              ],
            },
          },
        },
        'x-kn-order': 1,
      },
      rowKey: {
        ...PATH,
        title: 'Row key',
        description: "The path of a row's key.",
        default: ['id'],
        'x-kn-order': 2,
      },
      select: {
        type: 'string',
        title: 'Selection entry',
        description: 'A string state entry: choosing a row writes its key.',
        pattern: '^[a-z][A-Za-z0-9]*$',
        maxLength: 64,
        'x-kn-state': 'string',
        'x-kn-order': 3,
      },
      rowActions: {
        type: 'array',
        title: 'Row actions',
        maxItems: 4,
        items: {
          anyOf: [
            {
              type: 'object',
              required: ['kind', 'label', 'route'],
              additionalProperties: false,
              properties: {
                kind: { const: 'navigate' },
                label: { type: 'string', maxLength: 200, 'x-kn-bindable': true },
                route: { type: 'string', maxLength: 200, description: 'A ui-routes name.' },
                params: {
                  type: 'object',
                  additionalProperties: PATH,
                  description: 'Each route param, from a path into the row.',
                },
              },
            },
            {
              type: 'object',
              required: ['kind', 'label', 'module', 'route'],
              additionalProperties: false,
              properties: {
                kind: { const: 'moduleRoute' },
                label: { type: 'string', maxLength: 200, 'x-kn-bindable': true },
                module: { type: 'string', pattern: '^[a-z][a-z0-9-]{1,62}$' },
                route: { type: 'string', pattern: '^[a-z][a-z0-9-]{0,55}$' },
                method: {
                  type: 'string',
                  enum: ['GET', 'POST', 'DELETE'],
                  description: '`POST` by default; `GET` only with `save`, its default.',
                },
                save: {
                  type: 'boolean',
                  description:
                    "A GET whose answer is a file, saved on the user's device; named by its Content-Disposition, else by fileName.",
                },
                fileName: {
                  ...PATH,
                  description: "A save's file name when the answer names none: a path into the row.",
                },
                type: { type: 'string', maxLength: 100, description: "A POST's JSON:API data type." },
                params: {
                  type: 'array',
                  maxItems: 8,
                  items: PATH,
                  description: "One path into the row per * segment of the route's path, in order.",
                },
                confirm: { type: 'string', maxLength: 200, description: 'A message key asked before the call.' },
              },
            },
          ],
        },
        'x-kn-order': 4,
      },
      label: {
        type: 'string',
        title: 'Accessible name',
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 5,
      },
      empty: {
        type: 'string',
        title: 'Empty message',
        description: 'A message key shown when there are no rows.',
        maxLength: 200,
        'x-kn-order': 6,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'data-table',
    parts: [
      { id: 'data-table-action', description: 'A row action.' },
      { id: 'data-table-action-error', description: "The module's message after a row action's call failed." },
      { id: 'data-table-empty', description: 'The row shown when there are none.' },
      { id: 'data-table-error', description: 'The source failed, with Retry.' },
      { id: 'data-table-loading', description: 'The placeholder while the source reads.' },
      { id: 'data-table-more', description: 'Load more: shown while the source has a next page.' },
      { id: 'data-table-row', description: 'One row.' },
      { id: 'data-table-select', description: "The first cell's button that chooses the row, when select is set." },
    ],
  },
  a11y: {
    pattern: 'table',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the row buttons, the row actions and Load more.' },
      { keys: 'Enter, Space', action: 'Chooses a row, runs a row action or loads more rows.' },
    ],
    notes:
      'A native table with column headers. A chosen row has `aria-selected`; its button `aria-pressed`. A failed row action is announced with `role="alert"`.',
  },
};
