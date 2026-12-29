import type { ComponentDescriptor } from '@kn/sdk';
import { valueInputProps } from './value-input-props.ts';

const FORMATS = ['qr', 'ean-13', 'ean-8', 'upc-a', 'upc-e', 'code-128', 'code-39', 'itf', 'data-matrix', 'pdf417'];

/** `kn.scan-input`: a barcode or QR code read into text (kn-dev spec p2/45 R29–R31). */
export const scanInputDescriptor: ComponentDescriptor = {
  key: 'kn.scan-input',
  displayName: 'Scan input',
  description:
    "Reads a barcode or QR code through the host's scanner, or a typed code, into a string view state entry or a STRING field inside a record form, checked against a pattern; then runs its scan event.",
  category: 'data',
  icon: 'scan-barcode',
  version: '1.0.1',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: { module: '@kn/blocks', name: 'ScanInput' },
  propsSchema: {
    type: 'object',
    required: ['label'],
    additionalProperties: false,
    properties: {
      ...valueInputProps('string', 'STRING', ['STRING']),
      formats: {
        type: 'array',
        title: 'Formats',
        description: 'The code formats the scanner looks for. Default: qr, code-128 and ean-13.',
        minItems: 1,
        maxItems: 10,
        uniqueItems: true,
        items: { type: 'string', enum: FORMATS },
        'x-kn-order': 6,
      },
      pattern: {
        type: 'string',
        title: 'Pattern',
        description: "A regular expression the whole text must match, in a field validation pattern's dialect.",
        maxLength: 200,
        'x-kn-order': 7,
      },
      manual: {
        type: 'boolean',
        title: 'Manual entry',
        description: 'A text field beside the scan button; where the host cannot scan it is the only input.',
        default: true,
        'x-kn-order': 8,
      },
    },
  },
  events: [{ name: 'scan', description: 'A code was read (or entered) and written.', payloadSchema: null }],
  slots: [],
  testIds: {
    root: 'kn-scan-input',
    parts: [
      { id: 'kn-scan-input-manual', description: 'The manual text field: Enter sends it.' },
      { id: 'kn-scan-input-scan', description: 'The scan button, shown only where the host offers a scanner.' },
    ],
  },
  a11y: {
    pattern: 'group',
    keyboard: [{ keys: 'Enter', action: 'In the manual field, reads the typed code.' }],
    notes:
      'The scan button is named "Scan <label>"; the manual field is labelled by the label. A result is announced in a polite live region ("Scanned: <text>"); a mismatch is shown in text. The web camera dialog is a WAI-ARIA dialog with a Cancel button and a text alternative for the viewfinder. At compact the scan button comes first, full width.',
  },
};
