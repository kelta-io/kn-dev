import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.related-list`: The child records that reference the page's record, under the child's own authorization. It links to the full list when more rows exist. */
export const relatedListDescriptor: ComponentDescriptor = {
  key: 'kn.related-list',
  displayName: 'Related list',
  description:
    "The child records that reference the page's record, under the child's own authorization. It links to the full list when more rows exist.",
  category: 'data',
  icon: 'list',
  version: '1.3.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: {
    module: '@kn/blocks',
    name: 'RelatedList',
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
        'x-kn-order': 0,
      },
      field: {
        type: 'string',
        title: 'Reference field',
        description: "The child's reference to this record's collection.",
        'x-kn-order': 1,
        'x-kn-field': { of: { prop: 'collection' }, reference: true },
      },
      columns: {
        type: 'array',
        title: 'Columns',
        description: 'Field names; default the display field and up to seven others.',
        items: {
          type: 'string',
          'x-kn-field': { of: { prop: 'collection' } },
        },
        uniqueItems: true,
        'x-kn-order': 2,
      },
      sortField: {
        type: 'string',
        title: 'Sort field',
        'x-kn-order': 3,
        'x-kn-field': { of: { prop: 'collection' } },
      },
      sortDirection: {
        type: 'string',
        title: 'Sort direction',
        enum: ['asc', 'desc'],
        default: 'asc',
        'x-kn-order': 4,
      },
      limit: {
        type: 'integer',
        title: 'Rows',
        minimum: 1,
        maximum: 200,
        default: 5,
        'x-kn-order': 5,
      },
      title: {
        type: 'string',
        title: 'Title',
        description: "Default the child collection's name.",
        maxLength: 200,
        'x-kn-order': 6,
      },
      edit: {
        type: 'boolean',
        title: 'Edit in place',
        description: 'Cells of editable fields edit in place; a row saves as one write when the user leaves it.',
        default: false,
        'x-kn-order': 7,
      },
      create: {
        type: 'boolean',
        title: 'Add rows',
        description:
          "An Add row action; with a parent field, also Add under a row. The reference is set to the page's record.",
        default: false,
        'x-kn-order': 8,
      },
      delete: {
        type: 'boolean',
        title: 'Delete rows',
        description: 'A Delete row action, after a confirmation.',
        default: false,
        'x-kn-order': 9,
      },
      orderField: {
        type: 'string',
        title: 'Order field',
        description:
          "A stored numeric field that holds each row's position among its siblings; rows sort by it and can be moved.",
        'x-kn-order': 10,
        'x-kn-field': { of: { prop: 'collection' }, types: ['INTEGER', 'LONG', 'DOUBLE', 'RATE', 'PERCENT'] },
      },
      parentField: {
        type: 'string',
        title: 'Parent field',
        description: "The child collection's self lookup: rows nest under their parent row.",
        'x-kn-order': 11,
        'x-kn-field': { of: { prop: 'collection' }, reference: true },
      },
      maxDepth: {
        type: 'integer',
        title: 'Levels',
        description: 'With a parent field: how many levels below the roots are read.',
        minimum: 1,
        maximum: 5,
        default: 3,
        'x-kn-order': 12,
      },
      totals: {
        type: 'array',
        title: 'Totals',
        description: 'A totals row over every child row, read with _aggregate.',
        maxItems: 8,
        items: {
          type: 'object',
          required: ['measure'],
          additionalProperties: false,
          properties: {
            measure: { type: 'string', enum: ['sum', 'avg', 'min', 'max', 'count'] },
            field: {
              type: 'string',
              description: 'The measured field; none for count.',
              'x-kn-field': { of: { prop: 'collection' } },
            },
          },
        },
        'x-kn-order': 13,
      },
      totalsOf: {
        type: 'string',
        title: 'Totals count',
        description: 'With a parent field: whether totals count every row or the roots only.',
        enum: ['all', 'roots'],
        default: 'all',
        'x-kn-order': 14,
      },
      minRows: {
        type: 'integer',
        title: 'Required rows',
        description: 'In a create form: how many rows the record needs before it can be saved.',
        minimum: 0,
        maximum: 20,
        default: 0,
        'x-kn-order': 15,
      },
    },
    additionalProperties: false,
    required: ['collection', 'field'],
  },
  events: [],
  slots: [],
  testIds: {
    root: 'related-list',
    parts: [
      {
        id: 'error-message',
        description: 'The load error, with Retry.',
      },
      {
        id: 'related-add',
        description: 'Adds a row at the end of the roots.',
      },
      {
        id: 'related-cancel-{index}',
        description: 'Cancels the open row.',
      },
      {
        id: 'related-cell-{cell}',
        description: 'One cell of a row (`{cell}` is `<row index>-<field>`); its control while the row is edited.',
      },
      {
        id: 'related-delete-confirm',
        description: 'Confirms deleting a row.',
      },
      {
        id: 'related-more',
        description: 'Opens the full list when more rows exist.',
      },
      {
        id: 'related-row-error-{index}',
        description: "A row's errors and notices.",
      },
      {
        id: 'related-row-menu-{index}',
        description: "A row's menu: Add under, Move up, Move down, Delete.",
      },
      {
        id: 'related-row-{index}',
        description: 'One child record.',
      },
      {
        id: 'related-save-{index}',
        description: 'Saves the open row.',
      },
      {
        id: 'related-totals',
        description: 'The totals row.',
      },
    ],
  },
  a11y: {
    pattern: 'grid',
    keyboard: [
      {
        keys: 'Tab',
        action: 'Moves to each record link and the full list link; in an edited row, to its next editable cell.',
      },
      {
        keys: 'Arrow keys',
        action: 'With edit, create or delete: move between cells of the grid.',
      },
      {
        keys: 'Enter, F2',
        action: 'Opens the cell; Enter on the last editable cell of the row saves it.',
      },
      {
        keys: 'Escape',
        action: 'Cancels the cell; a second Escape cancels the row.',
      },
    ],
    notes:
      'A section labelled by its h2 with a native table. With edit, create or delete it is an ARIA grid, a treegrid (aria-level, aria-expanded, aria-setsize, aria-posinset) when rows nest; leaving a row saves it, row errors are announced politely, and rows move from the row menu without a drag.',
  },
};
