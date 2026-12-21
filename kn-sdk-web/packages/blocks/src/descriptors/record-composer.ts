import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.record-composer`: a note, a task or a file added to a record (kn-dev spec p8/25 R23). */
export const recordComposerDescriptor: ComponentDescriptor = {
  key: 'kn.record-composer',
  displayName: 'Record composer',
  description:
    "Adds a note, a task or a file to a record, as its collection's composer allows and the user may. Shown only when there is something the user may add.",
  category: 'data',
  icon: 'pencil',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'RecordComposer' },
  propsSchema: {
    type: 'object',
    additionalProperties: false,
    properties: {
      collection: {
        type: 'string',
        title: 'Collection',
        description: "The record's collection. Default: the enclosing record detail's.",
        'x-kn-ref': { type: 'collections', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      record: {
        type: 'string',
        title: 'Record id',
        description: "Default: the enclosing record detail's.",
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'record-composer',
    parts: [
      { id: 'composer-attach', description: 'Attaches a file to the record.' },
      { id: 'composer-attach-done', description: 'The attached file, announced.' },
      { id: 'composer-attach-error', description: "The module's message, or why the upload failed." },
      { id: 'composer-attach-input', description: 'The hidden file input the button opens.' },
      { id: 'composer-cancel', description: 'Clears the form.' },
      { id: 'composer-failure', description: 'Why the entry was refused; the draft is kept.' },
      { id: 'composer-placeholder', description: 'The one-line form, until focused.' },
      { id: 'composer-submit', description: 'Adds the entry.' },
      { id: 'composer-type-{type}', description: 'Chooses a note or a task.' },
      { id: 'field-{field}', description: "A field's control, as the record form's." },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      { keys: 'Tab', action: 'Focusing the one-line form opens it and moves to its first field.' },
      { keys: 'Enter', action: 'In a single-line field, adds the entry.' },
    ],
    notes:
      'A named section holding a form. The type buttons are toggle buttons; a refusal and an upload failure are announced with `role="alert"`, an attached file with `role="status"`.',
  },
};
