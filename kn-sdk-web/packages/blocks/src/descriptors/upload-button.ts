import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.upload-button`: Uploads a file to a module's object storage (kn-dev spec p4/16 G7). */
export const uploadButtonDescriptor: ComponentDescriptor = {
  key: 'kn.upload-button',
  displayName: 'Upload button',
  description:
    "Uploads one file through a module: the module's route creates the file's row and answers a presigned link, the file goes straight to it, then the complete route is called. Shown only when the user may call both routes.",
  category: 'actions',
  icon: 'upload',
  version: '1.1.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web', 'apple'],
  codeExport: { module: '@kn/blocks', name: 'UploadButton' },
  propsSchema: {
    type: 'object',
    required: ['module', 'route', 'complete', 'type', 'label'],
    additionalProperties: false,
    properties: {
      module: {
        type: 'string',
        title: 'Module',
        description: 'The id of the installed module.',
        pattern: '^[a-z][a-z0-9-]{1,62}$',
        'x-kn-order': 0,
      },
      route: {
        type: 'string',
        title: 'Create route',
        description: 'The route that creates the row and answers meta.upload (presigned-upload.v1).',
        pattern: '^[a-z][a-z0-9-]{0,55}$',
        'x-kn-order': 1,
      },
      complete: {
        type: 'string',
        title: 'Complete route',
        description: 'The route that completes the upload; its one * segment is the created id.',
        pattern: '^[a-z][a-z0-9-]{0,55}$',
        'x-kn-order': 2,
      },
      type: {
        type: 'string',
        title: 'Request type',
        description: "The JSON:API type of the create's data.",
        maxLength: 100,
        'x-kn-order': 3,
      },
      label: { type: 'string', title: 'Label', maxLength: 200, 'x-kn-bindable': true, 'x-kn-order': 4 },
      attributes: {
        type: 'object',
        title: 'More attributes',
        description: "Sent with the file's name, size, declared type and SHA-256, such as the record it belongs to.",
        additionalProperties: { type: ['string', 'number', 'boolean', 'null'], 'x-kn-bindable': true },
        'x-kn-order': 5,
      },
      accept: {
        type: 'string',
        title: 'Accepted types',
        description: "The file chooser's accept list, such as image/*,.pdf.",
        maxLength: 500,
        'x-kn-order': 6,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'upload-button',
    parts: [
      { id: 'upload-button-done', description: 'The uploaded file, announced.' },
      { id: 'upload-button-error', description: "The module's message, or why the upload failed." },
      { id: 'upload-button-input', description: 'The hidden file input the button opens.' },
    ],
  },
  a11y: {
    pattern: 'button',
    keyboard: [{ keys: 'Enter, Space', action: 'Opens the file chooser.' }],
    notes:
      'A native button, disabled and `aria-busy` while uploading. A failure is announced with `role="alert"`, success with `role="status"`.',
  },
};
