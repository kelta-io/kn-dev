import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.signature-input`: a signature stored as a kn-files attachment on a record (kn-dev spec p2/45 R12–R19). */
export const signatureInputDescriptor: ComponentDescriptor = {
  key: 'kn.signature-input',
  displayName: 'Signature',
  description:
    "Captures a drawn or typed signature as an image attached to the record in context (kn-files). Who signed and when are kn-files' own record of the attachment, never the client's. Shown read-only to a caller who cannot edit the record.",
  category: 'data',
  icon: 'pen-line',
  version: '1.0.1',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'SignatureInput' },
  propsSchema: {
    type: 'object',
    required: ['label'],
    additionalProperties: false,
    properties: {
      label: {
        type: 'string',
        title: 'Label',
        description: "The pad's accessible name.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      consent: {
        type: 'string',
        title: 'Consent',
        description: 'What the signer agrees to, shown above the pad and read as its description.',
        maxLength: 2000,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      field: {
        type: 'string',
        title: 'Field',
        description:
          'A JSON field of the record that receives {attachment, sha256, method}. Without it, the newest signature of this node on the record is the current one.',
        pattern: '^[a-zA-Z][a-zA-Z0-9_]{0,99}$',
        'x-kn-order': 2,
        'x-kn-field': { of: 'record', types: ['JSON'] },
      },
      typed: {
        type: 'boolean',
        title: 'Offer a typed signature',
        description: 'Offer "Type your name" beside drawing, for keyboard and assistive technology users.',
        default: true,
        'x-kn-order': 3,
      },
      record: {
        type: 'object',
        title: 'Record',
        description: 'The record to sign. Default: the enclosing record detail or form.',
        required: ['collection', 'id'],
        additionalProperties: false,
        properties: {
          collection: { type: 'string', maxLength: 100, 'x-kn-bindable': true },
          id: { type: 'string', maxLength: 100, 'x-kn-bindable': true },
        },
        'x-kn-order': 4,
      },
      minInk: {
        type: 'number',
        title: 'Least ink',
        description: "Total stroke length Sign needs, in the pad's widths.",
        minimum: 0.01,
        maximum: 2,
        default: 0.15,
        'x-kn-order': 5,
      },
    },
  },
  events: [],
  slots: [],
  testIds: {
    root: 'kn-signature-input',
    parts: [
      { id: 'kn-signature-clear', description: 'Clears the pad.' },
      { id: 'kn-signature-current', description: '"Signed by <name> on <date>" of the current signature.' },
      { id: 'kn-signature-error', description: 'Why the last step failed.' },
      { id: 'kn-signature-name', description: 'The typed name field.' },
      { id: 'kn-signature-pad', description: 'The drawing pad (role img), or the typed preview.' },
      { id: 'kn-signature-sign', description: 'Signs: renders, stores and links the signature.' },
      { id: 'kn-signature-status', description: 'Save first, loading, or why the control cannot show.' },
      { id: 'kn-signature-typed', description: 'The "Type your name" toggle (aria-pressed).' },
      { id: 'kn-signature-view', description: "Opens the current signature's download link." },
    ],
  },
  a11y: {
    pattern: 'group',
    keyboard: [
      { keys: 'Enter, Space', action: 'On "Type your name": switches to a typed signature.' },
      { keys: 'Tab', action: 'Moves through the toggle, the name field, Clear and Sign.' },
    ],
    notes:
      'The pad is role="img" named by the label, with the consent text as its description; pointer, touch and stylus draw, and scrolling is suppressed only inside the pad. A typed signature works with the keyboard alone. A failure is announced with role="alert", the signed state with role="status".',
  },
};
