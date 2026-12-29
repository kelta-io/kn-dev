import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.field-binder` (kn-dev spec p8/40): the control for a prop or setting that names a field. */
export const fieldBinderDescriptor: ComponentDescriptor = {
  key: 'kn.field-binder',
  displayName: 'Field binder',
  description:
    'Chooses a field of a collection, or a list of them, from a searchable tree that opens to-one relationships in place. Where the surface stores it, an entry also takes a label, a format or a formula. Controlled; a stored name the collection lacks stays until the person changes it.',
  category: 'data',
  icon: 'search',
  version: '1.0.0',
  placements: [],
  codeExport: { module: '@kn/blocks', name: 'FieldBinder' },
  propsSchema: {
    type: 'object',
    properties: {
      collection: {
        type: 'string',
        title: 'Collection',
        description: 'The collection whose fields are offered.',
        'x-kn-ref': { type: 'collections', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 0,
      },
      through: {
        type: 'string',
        title: 'Through reference',
        description: 'Offer the fields of the collection this reference field points at instead.',
        'x-kn-field': { of: { prop: 'collection' }, reference: true },
        'x-kn-order': 1,
      },
      fillFirst: {
        type: 'string',
        title: 'Fill first',
        description: 'The title of the prop to fill first, shown while there is no collection.',
        'x-kn-order': 2,
      },
      multiple: { type: 'boolean', title: 'A list of fields', default: false, 'x-kn-order': 3 },
      maxItems: { type: 'integer', title: 'Most entries of a list', minimum: 1, 'x-kn-order': 4 },
      uniqueItems: { type: 'boolean', title: 'Each field once', default: false, 'x-kn-order': 5 },
      hops: {
        type: 'integer',
        title: 'Relationships',
        description: 'How many to-one relationships a path may follow.',
        minimum: 0,
        maximum: 5,
        default: 0,
        'x-kn-order': 6,
      },
      types: {
        type: 'array',
        title: 'Field types',
        description: 'The field types that fit; absent: any.',
        items: { type: 'string' },
        'x-kn-order': 7,
      },
      reference: { type: 'boolean', title: 'Only references', default: false, 'x-kn-order': 8 },
      takesValues: {
        type: 'boolean',
        title: 'Label, format and formula',
        description: 'The surface stores a value object too.',
        default: false,
        'x-kn-order': 9,
      },
      names: { type: 'boolean', title: 'Show stored names', default: true, 'x-kn-order': 10 },
      label: { type: 'string', title: 'Label', 'x-kn-order': 11 },
      disabled: { type: 'boolean', title: 'Disabled', default: false, 'x-kn-order': 12 },
    },
    additionalProperties: false,
  },
  events: [
    {
      name: 'change',
      description:
        'The stored value: a field or path, an object with its label and format or its formula, a list of them with `multiple`, or nothing once cleared.',
      payloadSchema: {},
    },
  ],
  slots: [],
  testIds: {
    root: 'field-binder',
    parts: [
      { id: 'field-binder-add', description: 'Adds a field to a list.' },
      { id: 'field-binder-chip', description: 'The chosen field of a single binder, or the button that chooses one.' },
      { id: 'field-binder-chip-{index}', description: "A row's chosen field." },
      { id: 'field-binder-clear', description: 'Clears a single binder.' },
      { id: 'field-binder-drag-{index}', description: "A row's drag handle." },
      { id: 'field-binder-fill-first', description: 'Says which prop to fill first.' },
      { id: 'field-binder-format', description: "Opens the editor on the field's label and format." },
      { id: 'field-binder-item-{index}', description: 'A row of a list.' },
      { id: 'field-binder-limit', description: 'Says the most fields the list takes.' },
      { id: 'field-binder-menu-{index}', description: "A row's menu: Move up, Move down, Format and Remove." },
      { id: 'field-binder-row-{path}', description: 'A field of the tree, by its path.' },
      { id: 'field-binder-search', description: 'The search box of the open binder.' },
      { id: 'field-binder-tree', description: 'The tree of fields.' },
      { id: 'field-binder-use-formula', description: 'Opens the editor on a formula.' },
      { id: 'value-editor', description: 'The editor of a label, a format and a formula.' },
    ],
  },
  a11y: {
    pattern: 'combobox',
    keyboard: [
      { keys: 'Enter or Space', action: 'Opens the binder on the search box.' },
      { keys: 'ArrowDown, ArrowUp', action: 'Moves through the fields.' },
      { keys: 'ArrowRight, ArrowLeft', action: 'Opens and closes a relationship.' },
      { keys: 'Tab', action: 'Completes the highlighted name while searching.' },
      { keys: 'Enter', action: 'Chooses the highlighted field.' },
      { keys: 'Escape', action: 'Closes the binder and returns the focus to the chip.' },
    ],
    notes:
      "The search box is a combobox that controls a tree; each row's name holds its label, type and path, and why it does not fit. The number of matches is announced. A list is reordered from each row's menu.",
  },
};
