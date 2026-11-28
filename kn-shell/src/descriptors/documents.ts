import type { ComponentDescriptor } from '@kn/sdk';

/** `kn.documents` (kn-dev spec p6/12 C30): a record's generated PDF documents. */
export const documentsDescriptor: ComponentDescriptor = {
  key: 'kn.documents',
  displayName: 'Documents',
  description:
    "On a record page: the record's generated PDF documents, newest first. It generates one from a template the caller may use, shows its pages, downloads the PDF and deletes it when the caller holds DELETE_DOCUMENTS.",
  category: 'data',
  icon: 'file-text',
  version: '1.0.0',
  placements: ['view'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      collection: {
        type: 'string',
        title: 'Collection',
        description: "The record's collection; bind it to the page's route.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      record: {
        type: 'string',
        title: 'Record',
        description: "The record's id; bind it to the page's route.",
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
    },
    required: ['collection', 'record'],
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'documents-block',
    parts: [
      { id: 'documents-list', description: "The record's documents." },
      { id: 'documents-row', description: 'One document: its name, template, author, date and pages.' },
      { id: 'documents-empty', description: 'The record has no document.' },
      { id: 'documents-error', description: 'The documents could not be read.' },
      { id: 'documents-generate', description: 'Generate PDF: shown only when a template may be used.' },
      { id: 'documents-picker', description: 'The template picker, when several templates may be used.' },
      { id: 'documents-viewer', description: "The viewer dialog of a document's page images." },
      { id: 'documents-page', description: 'The page image shown.' },
      { id: 'documents-download', description: 'Downloads the PDF.' },
      { id: 'documents-delete', description: 'Deletes a document: shown only with DELETE_DOCUMENTS.' },
    ],
  },
  a11y: {
    pattern: 'list',
    keyboard: [
      { keys: 'Tab', action: "Moves between the documents' buttons." },
      { keys: 'Enter', action: 'Opens a document, generates, downloads or deletes.' },
      { keys: 'Escape', action: 'Closes the viewer or the picker.' },
    ],
    notes: "Each page image's alternative text names its page number; paging buttons are disabled at either end.",
  },
};
