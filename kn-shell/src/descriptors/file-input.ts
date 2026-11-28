import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.file-input` (kn-dev spec p6/09 C18): a record form field that reads one file into its value. */
export const fileInputDescriptor: ComponentDescriptor = {
  key: 'kn.file-input',
  displayName: 'File input',
  description:
    "Inside a record form: a file picker for one field. It reads the chosen file in the browser and sets the field to {name, mediaType, content}, content the file's bytes in base64. A file over the limit is refused before it is read.",
  category: 'data',
  icon: 'file',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      field: {
        type: 'string',
        title: 'Field',
        description: "The field's name in the form's collection: a JSON field that takes {name, mediaType, content}.",
        'x-kn-order': 0,
      },
      accept: {
        type: 'array',
        title: 'Media types',
        description: 'The media types the picker offers; the server checks the type either way.',
        items: { type: 'string', maxLength: 255 },
        maxItems: 50,
        'x-kn-order': 1,
      },
      maxBytes: {
        type: 'integer',
        title: 'Largest file',
        description: 'The largest file read, in bytes; a larger one is refused before it is read.',
        minimum: 1,
        'x-kn-bindable': true,
        'x-kn-order': 2,
      },
      maxBytesSetting: {
        type: 'string',
        title: 'Largest file setting',
        description:
          'A client setting whose effective value is the largest file, in bytes; with maxBytes, the smaller wins.',
        maxLength: 200,
        'x-kn-order': 3,
      },
    },
    required: ['field'],
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'file-input-block',
    parts: [
      { id: 'file-input', description: "The field: its label, the chosen file's name and the error." },
      { id: 'file-input-control', description: 'The file picker.' },
      { id: 'file-input-unknown', description: 'Outside a record form, or the field is not on the collection.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Enter', action: 'Opens the file picker.' }],
    notes: "The field's label names the picker; a refused file shows its reason as an alert.",
  },
};
