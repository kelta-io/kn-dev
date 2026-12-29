// The document template setup blocks: the editor (kn-dev spec p6/12 C32, C33) and the New page's
// form (spec p6/17 R36).
import type { SetupDescriptor } from './types.ts';

const part = (id: string, description: string) => ({ id, description });

/** `kn.document-template-editor`: one template's page, regions, blocks, preview and history. */
export const documentTemplateEditorDescriptor: SetupDescriptor = {
  authorPermission: 'CUSTOMIZE_APPLICATION',
  key: 'kn.document-template-editor',
  displayName: 'Document template editor',
  description:
    "Edits one document template in place: the page setup, the header, body and footer on a page-sized canvas with the margins drawn, a palette of the template's blocks, each block's form with a field picker of the fields the admin may read, a table editor, a condition builder and an image picker with upload, a live preview against a sample record 600 ms after the last edit, the template's settings and its versions; saves the changed members with If-Match and shows each refusal at its block.",
  category: 'setup',
  icon: 'file',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      template: {
        type: 'string',
        title: 'Template',
        description: "The template's id.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      listRoute: {
        type: 'string',
        title: 'Template list route',
        description: 'Opened by Back.',
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 1,
      },
    },
    required: ['template'],
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'document-editor',
    parts: [
      part('document-editor-save', 'Saves the changed members with If-Match; disabled without changes.'),
      part('document-editor-dirty', 'Shown while the draft differs from the saved version.'),
      part('document-editor-conflict', 'Says a newer version was saved, with reload and overwrite.'),
      part('document-editor-reload', 'Loads the saved version, dropping the draft.'),
      part('document-editor-overwrite', 'Saves the draft over the newer version.'),
      part('document-editor-problem-count', "The number of the save's or the preview's problems."),
      part('document-editor-problem', 'The problems at a block, a field or the page.'),
      part('document-editor-palette', 'The block palette.'),
      part('document-editor-add-{type}', 'Adds a block of the type to the chosen list, after the selected block.'),
      part('document-editor-canvas', 'The page, with data-page in millimetres.'),
      part('document-editor-list', 'A block list (a region, a column, a branch), with data-list; chooses it.'),
      part('document-editor-block', 'A block, with data-pointer and data-problem; selects it.'),
      part('document-editor-inspector', "The selected block's form, with data-block."),
      part('document-editor-page', 'The page setup and the file name.'),
      part('document-editor-page-size', 'The page size.'),
      part('document-editor-inlines', 'An inline list: text, fields, page number and count, time, line break.'),
      part('document-editor-field-path', "A field inline's path."),
      part('document-editor-condition', 'A condition: a comparison, all, any or not.'),
      part('document-editor-table', "A table's source, columns, sort, condition, empty text and footer."),
      part('document-editor-table-source', "A table's to-many source."),
      part('document-editor-asset', "An image's asset."),
      part('document-editor-asset-upload', 'Uploads a PNG or JPEG as a new asset and picks it.'),
      part('document-editor-settings', 'The Settings tab.'),
      part('document-editor-preview', 'The preview pane.'),
      part('document-editor-sample-search', 'Searches the sample record.'),
      part('document-editor-sample', 'The sample record.'),
      part('document-editor-page-count', "The preview's page count."),
      part('document-editor-warnings', "The preview's warnings."),
      part('document-editor-preview-page', 'One previewed page image.'),
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the header, the palette, the canvas lists and blocks, and the form.' },
      { keys: 'Enter', action: 'On a palette entry: adds that block. On a block or a list: selects it.' },
    ],
    notes:
      'Nothing needs dragging (WCAG 2.2 SC 2.5.7): blocks move with Move up and Move down buttons. Every control is labelled; problems are announced at their blocks; the page count is in a polite live region.',
  },
};

/** `kn.document-template-new`: a new document or form template from a name, a collection and a key. */
export const documentTemplateNewDescriptor: SetupDescriptor = {
  authorPermission: 'CUSTOMIZE_APPLICATION',
  key: 'kn.document-template-new',
  displayName: 'New template',
  description:
    'Asks what to make, a document or a form over an uploaded PDF, then a name, a collection and a key made from the name, and for a form its PDF and who signs it. Creates the inactive template and opens its editor. Shows each refusal at its field. Without `formEditRoute` it makes documents only.',
  category: 'setup',
  icon: 'file',
  version: '1.1.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      editRoute: {
        type: 'string',
        title: 'Edit route',
        description: "The document editor's route (`{id}`), opened after a document is created.",
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 0,
      },
      listRoute: {
        type: 'string',
        title: 'Template list route',
        description: 'Opened by Cancel.',
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 1,
      },
      formEditRoute: {
        type: 'string',
        title: 'Form edit route',
        description:
          "The form editor's route (`{id}`), opened after a form is created. Without it the choice of kind is not shown.",
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 2,
      },
      formListRoute: {
        type: 'string',
        title: 'Form list route',
        description: 'Opened by Cancel while a form is chosen; the template list route without it.',
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 3,
      },
    },
    required: ['editRoute'],
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'document-new',
    parts: [
      part('document-new-kind-{kind}', 'Chooses what to make: `document` or `form`.'),
      part('document-new-name', "The template's name."),
      part('document-new-collection', 'The collection whose records it is filled from.'),
      part('form-new-pdf', "A form's PDF."),
      part('document-new-key', 'The key, made from the name until it is typed.'),
      part('document-new-create', 'Creates the template; disabled until every field has a value.'),
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      { keys: 'Up, Down', action: 'On the choice of kind: chooses the other kind.' },
      { keys: 'Enter', action: 'In a text field: creates the template.' },
    ],
    notes: 'Every control is labelled; a refusal is announced at its field.',
  },
};
