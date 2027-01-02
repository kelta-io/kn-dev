import type { ComponentDescriptor } from '@kn/sdk';
import { EDIT_SESSION_PARTS } from './sharedParts.ts';

const NO_PROPS = { type: 'object', properties: {}, additionalProperties: false } as const;

/** A builder block's common parts: setup code, placed in a view. */
function block(
  key: string,
  displayName: string,
  description: string,
  testId: string | null,
  rest: Partial<ComponentDescriptor> = {},
): ComponentDescriptor {
  return {
    key,
    displayName,
    description,
    category: 'builder',
    icon: 'layout-grid',
    version: '1.0.0',
    placements: ['view'],
    codeExport: null,
    propsSchema: NO_PROPS,
    events: [],
    slots: [],
    testIds: { root: testId, parts: [] },
    a11y: {
      pattern: 'none',
      keyboard: [],
      notes: 'A labelled region; every action has a button and a key.',
    },
    ...rest,
  };
}

/** `kn.view-builder`: edits one `ui-views` row; the blocks in its slot share that draft. */
export const viewBuilderDescriptor = block(
  'kn.view-builder',
  'View builder',
  "Edits one view. The palette, canvas, inspector and diagnostics stand in its slot and share its draft, which the tab keeps with the page's words; undo and redo, a question before unsaved changes are left, and one answer when somebody saved meanwhile. Its versions open from the toolbar.",
  null,
  {
    version: '1.1.0',
    testIds: {
      root: null,
      parts: [
        { id: 'builder-history', description: "Opens the view's versions." },
        { id: 'builder-preview', description: 'Shows the page as its reader sees it.' },
        { id: 'builder-save', description: 'Saves what changed.' },
        { id: 'builder-publish', description: 'Saves and publishes, or unpublishes.' },
        ...EDIT_SESSION_PARTS,
      ],
    },
    propsSchema: {
      type: 'object',
      properties: {
        view: {
          type: 'string',
          title: 'View',
          description: "The view's name; a route binds it to a path parameter.",
          'x-kn-bindable': true,
          'x-kn-order': 0,
        },
        openRoute: {
          type: 'string',
          title: 'Open route',
          description: 'Where "Open" goes after a publish.',
          'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
          'x-kn-order': 1,
        },
        addRouteRoute: {
          type: 'string',
          title: 'Add route',
          description: 'Where "Add a route" goes after a publish.',
          'x-kn-order': 2,
        },
      },
      required: ['view'],
      additionalProperties: false,
    },
    slots: [{ name: 'children', description: "The builder's blocks.", multiple: true }],
  },
);

/** `kn.builder-palette`. */
export const builderPaletteDescriptor = block(
  'kn.builder-palette',
  'Builder palette',
  'Lists the catalog entries a view may place, by category, with a search.',
  'builder-palette',
);

/** `kn.builder-canvas`. */
export const builderCanvasDescriptor = block(
  'kn.builder-canvas',
  'Builder canvas',
  'Draws the view as its page, by the runtime, with its outline: a row for each node, with its actions in a menu. Alt and an arrow move a node, Delete removes it.',
  'builder-stage',
  {
    version: '1.1.0',
    testIds: {
      root: 'builder-stage',
      parts: [
        { id: 'builder-outline', description: "The page's nodes as a list." },
        { id: 'builder-node-{id}', description: 'One node in the outline.' },
        { id: 'builder-outline-menu', description: "A row's actions." },
      ],
    },
  },
);

/** `kn.builder-inspector`. */
export const builderInspectorDescriptor = block(
  'kn.builder-inspector',
  'Builder inspector',
  "Edits the selected node's props, bindings, visibility and events.",
  'builder-inspector',
);

/** `kn.builder-diagnostics`. */
export const builderDiagnosticsDescriptor = block(
  'kn.builder-diagnostics',
  'Builder diagnostics',
  "Lists the server validator's diagnostics; choosing one selects its node.",
  'builder-diagnostics',
);

/** `kn.view-new`. */
export const viewNewDescriptor = block(
  'kn.view-new',
  'New view',
  'Asks what to start from (blank or a view template), a display name and a name, creates an unpublished view and opens the builder.',
  null,
  {
    version: '1.1.0',
    propsSchema: {
      type: 'object',
      properties: {
        editRoute: {
          type: 'string',
          title: 'Edit route',
          description: "The builder's route.",
          'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
          'x-kn-order': 0,
        },
        collectionRoute: {
          type: 'string',
          title: 'Collection route',
          description: "A collection's page (`{id}`), where an omitted part is set.",
          'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
          'x-kn-order': 1,
        },
      },
      required: ['editRoute'],
      additionalProperties: false,
    },
  },
);

/** `kn.record-page-start` (spec p2/35 R16): a collection's "Record page" step. */
export const recordPageStartDescriptor = block(
  'kn.record-page-start',
  'Record page start',
  "Opens the builder on the collection's assigned record page or form, or on a new one: a page from the generated page or a page template, a form from the detail page.",
  null,
  {
    version: '1.1.0',
    propsSchema: {
      type: 'object',
      properties: {
        collection: {
          type: 'string',
          title: 'Collection',
          description: "The collection's id; a route binds it.",
          'x-kn-bindable': true,
          'x-kn-order': 0,
        },
        editRoute: {
          type: 'string',
          title: 'Edit route',
          description: "The builder's route, opened with the view's name.",
          'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
          'x-kn-order': 1,
        },
        slot: {
          type: 'string',
          title: 'Slot',
          description:
            'The record page (detail.page) or the record form (form.page); a form starts from the detail page.',
          enum: ['detail.page', 'form.page'],
          default: 'detail.page',
          'x-kn-order': 2,
        },
        collectionRoute: {
          type: 'string',
          title: 'Collection route',
          description: "A collection's page (`{id}`), where an omitted part is set.",
          'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
          'x-kn-order': 3,
        },
      },
      required: ['collection', 'editRoute'],
      additionalProperties: false,
    },
    a11y: {
      pattern: 'none',
      keyboard: [],
      notes: 'A busy region while it finds or creates the view; an error with Retry if it cannot.',
    },
  },
);
