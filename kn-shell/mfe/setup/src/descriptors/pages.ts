import type { ComponentDescriptorProp } from '@kn/sdk';
import { prop, type SetupDescriptor } from './types.ts';

// The blocks and record actions the setup pages became (spec p2/41): a setup screen is a view of
// blocks. Route names are `x-kn-ref` props, as on `kn.config-editor`; what a block writes is
// `x-kn-writes` on the prop whose literal value names it; `authorPermission` is what an author must
// hold to place the entry (R16).

const BLOCK: Pick<SetupDescriptor, 'category' | 'version' | 'placements' | 'codeExport' | 'events' | 'slots'> = {
  category: 'setup',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  events: [],
  slots: [],
};

const ACTION: Pick<SetupDescriptor, 'category' | 'version' | 'placements' | 'codeExport' | 'events' | 'slots'> = {
  category: 'actions',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  events: [],
  slots: [],
};

const NO_PROPS: SetupDescriptor['propsSchema'] = { type: 'object', properties: {}, additionalProperties: false };

const routeRef = { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' } as const;

const route = (title: string, order: number, description?: string): ComponentDescriptorProp => ({
  type: 'string',
  title,
  ...(description === undefined ? {} : { description }),
  'x-kn-ref': routeRef,
  'x-kn-order': order,
});

const PAGE_A11Y = (notes: string): SetupDescriptor['a11y'] => ({ pattern: 'none', keyboard: [], notes });

const TABLE_A11Y: SetupDescriptor['a11y'] = {
  pattern: 'table',
  keyboard: [{ keys: 'Tab', action: 'Moves through the rows and their actions.' }],
  notes: 'A labelled table; loading, empty and error states are distinct.',
};

const DIALOG_A11Y: SetupDescriptor['a11y'] = {
  pattern: 'alertdialog',
  keyboard: [{ keys: 'Escape', action: 'Closes the dialog without a change.' }],
  notes: 'A WAI-ARIA alert dialog naming its target as the server returned it (R19); focus returns to the menu.',
};

/** `kn.setup-stats`: counts of records, one per entry. */
export const setupStatsDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.setup-stats',
  icon: 'chart-column',
  displayName: 'Setup counts',
  description:
    'A count per entry: the records of a collection, optionally filtered. An entry the caller cannot read is left out.',
  propsSchema: {
    type: 'object',
    properties: {
      stats: {
        type: 'array',
        title: 'Counts',
        maxItems: 8,
        items: {
          type: 'object',
          properties: {
            label: { type: 'string', description: 'A message key.' },
            collection: { type: 'string' },
            filter: { type: 'object', additionalProperties: { type: ['string', 'number', 'boolean'] } },
          },
          required: ['label', 'collection'],
          additionalProperties: false,
        },
        'x-kn-order': 0,
      },
    },
    required: ['stats'],
    additionalProperties: false,
  },
  testIds: { root: 'setup-stats', parts: [] },
  a11y: PAGE_A11Y('A titled section of cards; each count has its label.'),
};

/** `kn.setup-directory`: the setup menu as a searchable directory. */
export const setupDirectoryDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.setup-directory',
  version: '1.1.0',
  icon: 'grid',
  displayName: 'Setup directory',
  description:
    "The setup menu's categories and entries, with pins and a search; entries the caller cannot open are left out.",
  propsSchema: {
    type: 'object',
    properties: {
      layout: {
        type: 'string',
        title: 'Layout',
        description: 'Cards with descriptions, or plain links in columns.',
        enum: ['cards', 'links'],
        default: 'cards',
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  testIds: {
    root: 'setup-home-page',
    parts: [
      { id: 'setup-category-{name}', description: "A category's section, by menu item name." },
      { id: 'setup-item-{name}', description: 'An entry, by route name.' },
      { id: 'setup-pin-{name}', description: 'Pins or unpins an entry.' },
      { id: 'setup-search-input', description: 'Filters the entries.' },
      { id: 'setup-search-clear', description: 'Clears the search.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [{ keys: '/', action: 'Moves focus to the search.' }],
    notes: 'Each category is a section with an h2.',
  },
};

/** `kn.collection-wizard`: steps over one draft, finished by a submit action. */
export const wizardDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.collection-wizard',
  icon: 'wand',
  displayName: 'Wizard',
  description:
    "Steps over one draft, kept while the screen is closed. Next waits for the step's checks; the last step runs the submit action.",
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: {
    type: 'object',
    properties: {
      submit: {
        type: 'string',
        title: 'Submit action',
        enum: ['core.collections.create'],
        'x-kn-order': 0,
      },
      cancelRoute: route('Cancel route', 1),
      doneRoute: route('Done route', 2, 'Opened with the new id.'),
      relatedRoute: route('Related route', 3, 'Opens a profile whose grant failed, with its id.'),
    },
    required: ['submit'],
    additionalProperties: false,
  },
  slots: [{ name: 'steps', description: 'The wizard steps, in order.', multiple: true }],
  testIds: {
    root: 'collection-wizard-page',
    parts: [
      { id: 'wizard-back-button', description: 'Goes to the previous step.' },
      { id: 'wizard-cancel-button', description: 'Leaves the wizard.' },
      { id: 'wizard-create-button', description: 'Runs the submit action on the last step.' },
      { id: 'wizard-grant-failures', description: 'The grants that failed after the create.' },
      { id: 'wizard-next-button', description: 'Goes to the next step.' },
      { id: 'wizard-step-indicator', description: 'The steps and the current one.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes:
      'The step indicator marks the current step with aria-current; a refused submit returns to the first step with each error at its input.',
  },
};

/** `kn.collection-wizard-step`: one step of `kn.collection-wizard`. */
export const wizardStepDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.collection-wizard-step',
  icon: 'list',
  displayName: 'Wizard step',
  description: 'One titled step of a wizard. A step that needs a create the caller lacks is left out.',
  propsSchema: {
    type: 'object',
    properties: {
      title: { type: 'string', title: 'Title', 'x-kn-bindable': true, 'x-kn-order': 0 },
      requiresCreate: {
        type: 'string',
        title: 'Requires create on',
        description: 'A collection; without create permission on it the step is left out.',
        'x-kn-order': 1,
      },
    },
    required: ['title'],
    additionalProperties: false,
  },
  slots: [{ name: 'children', description: "The step's blocks.", multiple: true }],
  testIds: { root: null, parts: [] },
  a11y: PAGE_A11Y("A section with the step's title as its h2; hidden while another step is current."),
};

/** `kn.collection-basics`: the collection wizard's basics. */
export const collectionBasicsDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.collection-basics',
  icon: 'form',
  displayName: 'Collection basics',
  description: "Display name, API name, immutable ID prefix, description and status of the wizard's new collection.",
  propsSchema: NO_PROPS,
  testIds: {
    root: null,
    parts: [
      { id: 'wizard-active-checkbox', description: 'Active.' },
      { id: 'wizard-description-input', description: 'The description.' },
      { id: 'wizard-display-name-input', description: 'The display name.' },
      { id: 'wizard-id-prefix-input', description: 'The suggested editable ID prefix, immutable after create.' },
      { id: 'wizard-name-input', description: 'The API name, derived until typed.' },
    ],
  },
  a11y: { pattern: 'form', keyboard: [], notes: 'Labelled inputs; errors at their inputs.' },
};

/** `kn.collection-header`: a collection's name, status and Edit and Delete. */
export const collectionHeaderDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.collection-header',
  icon: 'database',
  displayName: 'Collection header',
  description: "A collection's display name, API name, status and description, with Edit and a confirmed Delete.",
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Collection',
        description: "The collection's id; a route binds it.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      editRoute: route('Edit route', 1, 'Opened with the id.'),
    },
    required: ['id'],
    additionalProperties: false,
  },
  testIds: {
    root: null,
    parts: [
      { id: 'collection-api-name', description: 'The API name.' },
      { id: 'collection-description', description: 'The description, when set.' },
      { id: 'collection-status', description: 'Active or not.' },
      { id: 'collection-title', description: 'The display name, the h1.' },
      { id: 'delete-button', description: 'Deletes the collection after confirmation.' },
      { id: 'edit-button', description: 'Opens the edit route.' },
    ],
  },
  a11y: PAGE_A11Y(
    'An h1 with the display name and a description list; Delete names the collection in its confirmation.',
  ),
};

/** `kn.field-list-editor`: a collection's fields, or the wizard draft's. */
export const fieldListEditorDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.field-list-editor',
  version: '1.2.0',
  icon: 'columns',
  displayName: 'Field list editor',
  description:
    "A collection's fields with add, edit, reorder and confirmed delete, and optionally its validation rules; in draft mode, the wizard draft's fields.",
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Collection',
        description: "The collection's id; a route binds it.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      mode: { type: 'string', title: 'Mode', enum: ['record', 'draft'], default: 'record', 'x-kn-order': 1 },
      rules: { type: 'boolean', title: 'Validation rules', default: false, 'x-kn-order': 2 },
      pageRoute: route('Record page route', 3, "Opens the collection's record page, with its `id`."),
      formRoute: route('Record form route', 4, "Opens the collection's record form, with its `id`."),
      pagesRoute: route('Pages route', 5, 'Opens who gets which page of the collection, with its `id`.'),
    },
    additionalProperties: false,
  },
  testIds: {
    root: null,
    parts: [
      { id: 'collection-detail-page', description: 'The record mode.' },
      { id: 'add-field-button', description: 'Starts a new field.' },
      { id: 'delete-field-button-{index}', description: 'Deletes a field after confirmation.' },
      { id: 'edit-field-button-{index}', description: 'Edits a field.' },
      { id: 'field-dialog', description: 'The field form: a panel beside the list, a dialog on a narrow window.' },
      { id: 'field-page-link', description: 'Opens the record page.' },
      { id: 'field-form-link', description: 'Opens the record form.' },
      { id: 'field-pages-link', description: 'Opens who gets which page.' },
      { id: 'field-row-{index}', description: 'A field.' },
      { id: 'move-field-{index}', description: 'Moves a field: drag it, or Space and the arrow keys.' },
      { id: 'fields-table', description: 'The fields.' },
      { id: 'wizard-add-field-button', description: 'Adds a draft field.' },
      { id: 'wizard-edit-field-{index}', description: 'Edits a draft field.' },
      { id: 'wizard-field-row-{index}', description: 'A draft field.' },
      { id: 'wizard-fields-table', description: 'The draft fields.' },
      { id: 'wizard-no-fields', description: 'Shown with no draft field.' },
      { id: 'wizard-remove-field-{index}', description: 'Removes a draft field.' },
      { id: 'wizard-template-{key}', description: 'A field template.' },
    ],
  },
  a11y: {
    pattern: 'table',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the rows and their actions.' },
      {
        keys: 'Space',
        action: 'On a move handle, lifts the field; the arrows move it, Space drops it, Escape cancels.',
      },
    ],
    notes: 'A labelled table; system fields are marked and read-only; delete names the field in its confirmation.',
  },
};

/** `kn.collection-pages`: who gets which record page, form and added part of a collection (spec p8/38). */
export const collectionPagesDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.collection-pages',
  version: '1.0.0',
  icon: 'layout-grid',
  displayName: 'Collection pages',
  description:
    'Who gets which record page and form of a collection, and the parts added to them, with add, change, turn off and confirmed remove.',
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Collection',
        description: "The collection's id; a route binds it.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      viewRoute: route('View route', 1, 'Opens a view in the builder, with its `name`.'),
      collectionRoute: route('Collection route', 2, 'Leads back to the collection, with its `id`.'),
    },
    additionalProperties: false,
  },
  testIds: {
    root: 'collection-pages',
    parts: [
      { id: 'assignment-{name}', description: 'An assignment.' },
      { id: 'assignment-dialog', description: 'The form that adds or changes an assignment.' },
      { id: 'assignment-save', description: 'Saves the form.' },
      { id: 'assignments-back', description: 'Leads back to the collection.' },
      { id: 'assignments-form', description: 'The record forms.' },
      { id: 'assignments-form-add', description: 'Adds a record form.' },
      { id: 'assignments-form-generated', description: 'Says who gets the generated form.' },
      { id: 'assignments-page', description: 'The record pages.' },
      { id: 'assignments-page-add', description: 'Adds a record page.' },
      { id: 'assignments-page-generated', description: 'Says who gets the generated page.' },
      { id: 'assignments-parts', description: 'The added parts.' },
      { id: 'assignments-parts-add', description: 'Adds a part.' },
      { id: 'assignments-stale', description: 'Says the list was read again after a change by someone else.' },
    ],
  },
  a11y: {
    pattern: 'table',
    keyboard: [{ keys: 'Tab', action: 'Moves through the rows and their actions.' }],
    notes:
      'A section for each group; a refusal is an alert at its row; Remove names the collection, the slot and who it is for in its confirmation.',
  },
};

/** `kn.grant-matrix`: a profile's grants, or the wizard draft's. */
export const grantMatrixDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.grant-matrix',
  icon: 'shield',
  displayName: 'Grant matrix',
  description:
    "A profile's system, object or field grants, saved together; in draft mode, the grants the wizard gives its new collection.",
  authorPermission: 'MANAGE_USERS',
  propsSchema: {
    type: 'object',
    properties: {
      profile: {
        type: 'string',
        title: 'Profile',
        description: "The profile's id; a route binds it.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      scope: {
        type: 'string',
        title: 'Scope',
        enum: ['system', 'object', 'field'],
        default: 'system',
        'x-kn-order': 1,
      },
      mode: { type: 'string', title: 'Mode', enum: ['record', 'draft'], default: 'record', 'x-kn-order': 2 },
    },
    additionalProperties: false,
  },
  testIds: { root: null, parts: [{ id: 'wizard-authorization-step', description: 'The draft mode.' }] },
  a11y: {
    pattern: 'table',
    keyboard: [{ keys: 'Space', action: 'Toggles the focused grant.' }],
    notes: 'Each checkbox is labelled with its row and action; the save bar shows the unsaved count.',
  },
};

/** `kn.collection-review`: the wizard draft before the create. */
export const collectionReviewDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.collection-review',
  icon: 'check',
  displayName: 'Collection review',
  description: "The wizard draft's basics, grants and fields, and its display field choice.",
  propsSchema: NO_PROPS,
  testIds: {
    root: null,
    parts: [
      { id: 'wizard-display-field-select', description: 'The display field.' },
      { id: 'wizard-review-description', description: 'The description.' },
      { id: 'wizard-review-display-name', description: 'The display name.' },
      { id: 'wizard-review-fields', description: 'The fields.' },
      { id: 'wizard-review-grants', description: 'The profiles given access.' },
      { id: 'wizard-review-id-prefix', description: 'The ID prefix.' },
      { id: 'wizard-review-name', description: 'The API name.' },
      { id: 'wizard-review-status', description: 'Active or not.' },
    ],
  },
  a11y: { pattern: 'none', keyboard: [], notes: 'A description list and one labelled select.' },
};

/** `kn.profile-header`: a profile's name, badge and Edit, Copy and Delete. */
export const profileHeaderDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.profile-header',
  icon: 'user',
  displayName: 'Profile header',
  description:
    "A profile's name and description, Built in for a system profile, and Edit, Copy and Delete as the caller may.",
  authorPermission: 'MANAGE_USERS',
  propsSchema: {
    type: 'object',
    properties: {
      profile: {
        type: 'string',
        title: 'Profile',
        description: "The profile's id; a route binds it.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
    },
    required: ['profile'],
    additionalProperties: false,
  },
  testIds: { root: 'profile-editor-page', parts: [] },
  a11y: PAGE_A11Y('An h1 with the profile name; a built-in profile offers Copy only. Delete names the profile.'),
};

/** `kn.component-spec`: one section of a component's catalog entry. */
export const componentSpecDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.component-spec',
  version: '1.1.0',
  icon: 'puzzle',
  displayName: 'Component spec',
  description: "One section of a component's catalog entry: summary, props, events, slots, test ids or accessibility.",
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Component',
        description: "The catalog record's id; a route binds it.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      section: {
        type: 'string',
        title: 'Section',
        enum: ['summary', 'props', 'events', 'slots', 'testIds', 'a11y'],
        default: 'summary',
        'x-kn-order': 1,
      },
    },
    required: ['id'],
    additionalProperties: false,
  },
  testIds: {
    root: null,
    parts: [
      { id: 'component-a11y', description: 'The accessibility section.' },
      { id: 'component-events', description: 'The events section.' },
      { id: 'component-props', description: 'The props section.' },
      { id: 'component-slots', description: 'The slots section.' },
      { id: 'component-summary', description: 'The summary section.' },
      { id: 'component-test-ids', description: 'The test ids section.' },
      { id: 'event-{name}', description: 'An event.' },
      { id: 'prop-{path}', description: 'A prop, by its path.' },
      { id: 'slot-{name}', description: 'A slot.' },
    ],
  },
  a11y: PAGE_A11Y('A titled section; tables are labelled.'),
};

/** `kn.dependants-list`: what depends on a config item. */
export const dependantsListDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.dependants-list',
  icon: 'link',
  displayName: 'Dependants',
  description: 'The config items that depend on one item, from the dependency graph, one level deep.',
  propsSchema: {
    type: 'object',
    properties: {
      configType: { type: 'string', title: 'Config type', 'x-kn-bindable': true, 'x-kn-order': 0 },
      key: { type: 'string', title: 'Item key', 'x-kn-bindable': true, 'x-kn-order': 1 },
      id: {
        type: 'string',
        title: 'Item record',
        description: "Without key: the item record's id, whose key attribute is read.",
        'x-kn-bindable': true,
        'x-kn-order': 2,
      },
      recordsRoute: route('Records route', 3, 'Opens a dependant, with its config type as collection.'),
    },
    required: ['configType'],
    additionalProperties: false,
  },
  testIds: { root: 'component-used-by', parts: [{ id: 'used-by-{index}', description: 'A dependant.' }] },
  a11y: PAGE_A11Y('A titled list of links.'),
};

/** `kn.collection-cards`: the collections the caller may read, as cards. */
export const collectionCardsDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.collection-cards',
  icon: 'database',
  displayName: 'Collection cards',
  description: 'A card per collection the caller may read, with a search over name and display name.',
  propsSchema: {
    type: 'object',
    properties: { recordsRoute: route('Records route', 0, "Opens a collection's records, with its name.") },
    required: ['recordsRoute'],
    additionalProperties: false,
  },
  testIds: {
    root: 'resource-browser-page',
    parts: [
      { id: 'clear-search', description: 'Clears the search.' },
      { id: 'collection-card-{index}', description: 'A collection.' },
      { id: 'collection-search', description: 'Filters the cards.' },
      { id: 'collections-grid', description: 'The cards.' },
      { id: 'results-count', description: 'How many match.' },
    ],
  },
  a11y: PAGE_A11Y('A labelled search and a grid of links.'),
};

/** `kn.search-settings`: the search indexes and their rebuilds. */
export const searchSettingsDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.search-settings',
  icon: 'search',
  displayName: 'Search indexes',
  description: 'Each search index with its counts and job state, and rebuilds of one or all.',
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: NO_PROPS,
  testIds: {
    root: 'search-settings-page',
    parts: [
      { id: 'search-index-row-{collection}', description: "A collection's index." },
      { id: 'search-indexes-empty', description: 'Shown with no index.' },
      { id: 'search-indexes-table', description: 'The indexes.' },
      { id: 'search-job-state-all', description: 'The full rebuild state.' },
      { id: 'search-job-state-{collection}', description: "A collection's rebuild state." },
      { id: 'search-reindex-all', description: 'Rebuilds every index.' },
      { id: 'search-reindex-{collection}', description: "Rebuilds a collection's index." },
      { id: 'search-total-indexed', description: 'The total indexed.' },
    ],
  },
  a11y: TABLE_A11Y,
};

/** `kn.packages`: bundle install, export and history (kn-dev spec p2/36 R23, R24). */
export const packagesDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.packages',
  icon: 'box',
  displayName: 'Packages',
  description:
    'Installs a bundle: reads the file in the browser, shows the plan with destructive steps and kept changes apart, and applies it. Exports a bundle and lists past applies.',
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: {
    type: 'object',
    properties: {
      environment: {
        type: 'string',
        title: 'Environment',
        description: "The overlay a bundle's tree is planned with; `default` when empty.",
        pattern: '^[a-z][a-z0-9-]{0,62}$',
        'x-kn-order': 1,
      },
    },
    additionalProperties: false,
  },
  testIds: {
    root: 'packages-page',
    parts: [
      { id: 'packages-apply', description: 'Applies the plan.' },
      { id: 'packages-apply-block', description: 'Why the apply cannot run.' },
      { id: 'packages-conflicts', description: 'The changes the bundle keeps.' },
      { id: 'packages-destructive', description: 'The destructive steps.' },
      { id: 'packages-destructive-tick', description: 'Consents to the destructive steps.' },
      { id: 'packages-export', description: 'Exports a bundle.' },
      { id: 'packages-export-name', description: "The exported bundle's name." },
      { id: 'packages-export-version', description: "The exported bundle's version." },
      { id: 'packages-file', description: 'Picks a bundle file.' },
      { id: 'packages-history', description: 'Past applies.' },
      { id: 'packages-history-empty', description: 'Shown with no apply.' },
      { id: 'packages-plan', description: 'The plan.' },
      { id: 'packages-plan-button', description: 'Plans the bundle.' },
      { id: 'packages-plan-error', description: 'Why the plan failed.' },
      { id: 'packages-result', description: 'The apply result.' },
      { id: 'packages-result-error', description: 'Why the apply failed.' },
      { id: 'packages-seed', description: 'Includes the seed records.' },
      { id: 'packages-steps', description: 'The other steps.' },
    ],
  },
  a11y: PAGE_A11Y('A labelled file input, plan sections, consent checkbox, and a labelled history table.'),
};

/** `kn.user-tokens`: a user's personal access tokens. */
export const userTokensDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.user-tokens',
  icon: 'key-round',
  displayName: "User's API tokens",
  description:
    "Lists, creates and revokes a user's personal access tokens. A new token's value shows once and never leaves the block.",
  authorPermission: 'MANAGE_USERS',
  propsSchema: {
    type: 'object',
    properties: {
      user: {
        type: 'string',
        title: 'User',
        description: "The user's id; a route binds it.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      expiryChoices: {
        type: 'array',
        title: 'Expiry choices',
        description: 'Days a new token may last; empty hides the choice.',
        items: { type: 'integer', minimum: 1 },
        maxItems: 10,
        'x-kn-order': 1,
      },
      defaultExpiry: { type: 'integer', title: 'Default expiry', minimum: 1, 'x-kn-order': 2 },
    },
    required: ['user'],
    additionalProperties: false,
  },
  testIds: {
    root: 'user-api-tokens-block',
    parts: [
      { id: 'create-user-api-token-button', description: 'Opens the create form.' },
      { id: 'user-api-token-row-{id}', description: 'A token.' },
      { id: 'user-api-tokens-empty', description: 'Shown with no token.' },
      { id: 'user-api-tokens-table', description: 'The tokens.' },
    ],
  },
  a11y: TABLE_A11Y,
};

/** `kn.admin-changes`: the admin set's package rows the tenant changed, with reset. */
export const adminChangesDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.admin-changes',
  icon: 'history',
  displayName: 'Changed setup items',
  description:
    "The admin set's package rows that were modified, deleted or have a package update, each with its difference and Reset; Reset all resets the admin UI.",
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: {
    type: 'object',
    properties: {
      sets: {
        type: 'array',
        title: 'Admin set',
        description: 'Config types, each optionally narrowed to items whose content field is one of values.',
        minItems: 1,
        items: {
          type: 'object',
          properties: {
            configType: prop({ type: 'string', 'x-kn-writes': 'configType' }),
            field: { type: 'string' },
            values: { type: 'array', items: { type: 'string' } },
          },
          required: ['configType'],
          additionalProperties: false,
        },
        'x-kn-order': 0,
      },
    },
    required: ['sets'],
    additionalProperties: false,
  },
  testIds: {
    root: 'admin-changes',
    parts: [
      { id: 'admin-change-reset-{id}', description: 'Resets one item, by config type and key.' },
      { id: 'admin-change-{id}', description: 'A changed item, by config type and key.' },
      { id: 'admin-changes-empty', description: 'Shown when nothing differs from its package.' },
      { id: 'admin-changes-list', description: 'The changed items.' },
      { id: 'admin-changes-reset-all', description: 'Resets every admin UI item after confirmation.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'A titled list; each reset is confirmed in an alert dialog that shows the difference and names the item.',
  },
};

/** `kn.theme-editor`: one theme's colors, saved and activated. */
export const themeEditorDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.theme-editor',
  icon: 'palette',
  displayName: 'Theme editor',
  description:
    "A theme's light and dark colors with their contrast, saved to the theme; Activate makes it the tenant's theme.",
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: {
    type: 'object',
    properties: {
      id: {
        type: 'string',
        title: 'Theme',
        description: "The theme's id; empty creates one.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      mode: {
        type: 'string',
        title: 'Mode',
        description: '`new` creates a theme from the built-in colors.',
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      listRoute: route('List route', 2),
      recordRoute: route('Theme route', 3, 'Opened with the new id after a create.'),
    },
    additionalProperties: false,
  },
  testIds: {
    root: 'theme-editor',
    parts: [
      { id: 'theme-editor-activate', description: "Makes the theme the tenant's theme." },
      { id: 'theme-editor-display-name', description: "A new theme's display name." },
      { id: 'theme-editor-name', description: "A new theme's API name." },
      { id: 'theme-editor-save', description: 'Saves the theme.' },
      { id: 'theme-tokens', description: 'The color inputs and contrast readouts.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves through the colors and the buttons.' }],
    notes: 'Each color input is labelled with its token and mode; each contrast pair reads out its ratio.',
  },
};

/** `core.collections.create`: the collection wizard's submit action. */
export const collectionsCreateDescriptor: SetupDescriptor = {
  ...ACTION,
  key: 'core.collections.create',
  placements: [],
  icon: 'plus',
  displayName: 'Create collection',
  description:
    "kn.collection-wizard's submit action: one collection definition create, then the draft's grants. A failed grant keeps the collection and names the profile.",
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: NO_PROPS,
  testIds: { root: null, parts: [] },
  a11y: PAGE_A11Y('No surface of its own: kn.collection-wizard shows its outcome.'),
};

/** `core.collections.delete`: deletes a collection after confirmation. */
export const collectionsDeleteDescriptor: SetupDescriptor = {
  ...ACTION,
  key: 'core.collections.delete',
  icon: 'trash',
  displayName: 'Delete collection',
  description: 'A record action on a collection: confirms with its name, warns of the cascade, then deletes it.',
  authorPermission: 'CUSTOMIZE_APPLICATION',
  propsSchema: NO_PROPS,
  testIds: {
    root: null,
    parts: [
      { id: 'confirm-dialog-confirm', description: 'Confirms the delete.' },
      { id: 'confirm-dialog-target', description: 'The collection, as the server named it.' },
    ],
  },
  a11y: DIALOG_A11Y,
};

/** `core.profiles.edit`: a profile's name and description. */
export const profilesEditDescriptor: SetupDescriptor = {
  ...ACTION,
  key: 'core.profiles.edit',
  icon: 'pencil',
  displayName: 'Edit profile',
  description: 'A record action on a profile: changes its name and description. A built-in profile is not edited.',
  authorPermission: 'MANAGE_USERS',
  propsSchema: NO_PROPS,
  testIds: { root: null, parts: [] },
  a11y: { ...DIALOG_A11Y, pattern: 'dialog', notes: 'A WAI-ARIA dialog with a labelled form.' },
};

/** `core.profiles.copy`: a new profile with this one's grants. */
export const profilesCopyDescriptor: SetupDescriptor = {
  ...ACTION,
  key: 'core.profiles.copy',
  icon: 'copy',
  displayName: 'Copy profile',
  description: "A record action on a profile: a new profile with its grants, then that profile's page.",
  authorPermission: 'MANAGE_USERS',
  propsSchema: NO_PROPS,
  testIds: { root: null, parts: [] },
  a11y: { ...DIALOG_A11Y, pattern: 'dialog', notes: 'A WAI-ARIA dialog with a labelled form.' },
};
