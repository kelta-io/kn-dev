import type { ComponentDescriptor } from '@kn/sdk';

// The setup chrome's blocks (kn-dev spec p2/41 → The setup chrome): the view `core.chrome.setup`
// arranges them. `kn.breadcrumb` and `kn.menu` are `@kn/ui` primitives' keys, so the region blocks
// are `kn.setup-breadcrumb` and `kn.setup-menu`. Each renders a part the shell lends; the arrangement, routes and labels are props.

const COMMON: Pick<ComponentDescriptor, 'category' | 'version' | 'placements' | 'codeExport' | 'events'> = {
  category: 'setup',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  events: [],
};

const NO_PROPS: ComponentDescriptor['propsSchema'] = { type: 'object', properties: {}, additionalProperties: false };

const NO_TEST_IDS: ComponentDescriptor['testIds'] = { root: null, parts: [] };

const REGION: ComponentDescriptor['propsSchema']['properties'][string] = {
  type: 'string',
  title: 'Region',
  description: 'The p2/22 menu region whose items it shows.',
  enum: ['setup', 'user', 'app'],
  default: 'setup',
  'x-kn-order': 0,
};

/** `kn.setup-frame`: the setup chrome's landmarks. */
export const setupFrameDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.setup-frame',
  version: '1.1.0',
  displayName: 'Setup frame',
  description:
    'The setup chrome: the sidebar beside the page, or behind a menu button on a narrow window, and an optional header above the page.',
  icon: 'layout',
  propsSchema: {
    type: 'object',
    properties: {
      navigationLabel: {
        type: 'string',
        title: 'Navigation label',
        description: "Names the sidebar's navigation landmark.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  slots: [
    {
      name: 'header',
      description: 'A strip above the page, e.g. the breadcrumb; empty, it draws nothing.',
      multiple: true,
    },
    { name: 'main', description: 'The main area: it holds the outlet.', multiple: true },
    {
      name: 'sidebar',
      description: 'The sidebar: brand, links, search, the menu, the user menu; empty hides it.',
      multiple: true,
    },
  ],
  testIds: {
    root: 'setup-frame',
    parts: [
      { id: 'nav-collapse', description: 'Collapses the sidebar to icons, or expands it.' },
      { id: 'nav-menu-button', description: 'Opens the menu on a narrow window.' },
      { id: 'nav-panel', description: 'The menu, opened on a narrow window.' },
      { id: 'nav-sidebar', description: 'The sidebar.' },
    ],
  },
  a11y: {
    pattern: 'region',
    keyboard: [{ keys: 'Tab', action: 'The first stop is "Skip to content".' }],
    notes: 'A banner header and a labelled navigation landmark; the outlet holds the main landmark.',
  },
};

/** `kn.brand`: the workspace's brand. */
export const brandDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.brand',
  displayName: 'Brand',
  description: "The theme's logo, or the product mark, with the workspace name; it links to the app home.",
  icon: 'image',
  propsSchema: NO_PROPS,
  slots: [],
  testIds: {
    root: null,
    parts: [
      { id: 'brand-logo', description: "The theme's logo." },
      { id: 'brand-mark', description: 'The product mark.' },
    ],
  },
  a11y: {
    pattern: 'link',
    keyboard: [{ keys: 'Enter', action: 'Opens the app home.' }],
    notes: 'The logo is named by the workspace; the mark by the product.',
  },
};

/** `kn.setup-breadcrumb`: where the page sits under the setup home. */
export const breadcrumbDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.setup-breadcrumb',
  displayName: 'Breadcrumb',
  description: "The home route's title, then the current page's title.",
  icon: 'chevron-right',
  propsSchema: {
    type: 'object',
    properties: {
      homeRoute: {
        type: 'string',
        title: 'Home route',
        description: 'The route the first crumb opens.',
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 0,
      },
      homeLabel: {
        type: 'string',
        title: 'Home label',
        description: "The first crumb's text; empty uses the home route's title.",
        maxLength: 200,
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
    },
    required: ['homeRoute'],
    additionalProperties: false,
  },
  slots: [],
  testIds: NO_TEST_IDS,
  a11y: {
    pattern: 'navigation',
    keyboard: [{ keys: 'Enter', action: 'Opens the home route.' }],
    notes: 'A labelled breadcrumb navigation; the current page is marked.',
  },
};

/** `kn.shell-slot`: p2/34's chrome slot rows of area `setup`. */
export const shellSlotDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.shell-slot',
  displayName: 'Shell slot',
  description: 'The slot assignments of area setup for one chrome slot, each in its own error boundary.',
  icon: 'puzzle',
  propsSchema: {
    type: 'object',
    properties: {
      slot: {
        type: 'string',
        title: 'Slot',
        enum: ['shell.header', 'shell.overlay'],
        default: 'shell.header',
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  slots: [],
  testIds: NO_TEST_IDS,
  a11y: { pattern: 'none', keyboard: [], notes: 'Each assigned item carries its own semantics.' },
};

/** `kn.user-menu`: p2/22's `user` region. */
export const userMenuDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.user-menu',
  displayName: 'User menu',
  description: "The signed-in user's menu: the user region's items, with sign-out always present.",
  icon: 'user',
  propsSchema: NO_PROPS,
  slots: [],
  testIds: {
    root: null,
    parts: [
      { id: 'user-menu-button', description: 'Opens the menu.' },
      { id: 'user-menu-sign-out', description: 'Signs out.' },
    ],
  },
  a11y: {
    pattern: 'menu',
    keyboard: [{ keys: 'Enter, Space', action: 'Opens the menu; arrows move, Escape closes.' }],
    notes: 'A menu button and its menu.',
  },
};

/** `kn.setup-menu`: one region's items. */
export const menuDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.setup-menu',
  version: '1.1.0',
  displayName: 'Menu',
  description: "A menu region's items as links and groups, or its last-resort item.",
  icon: 'menu',
  propsSchema: {
    type: 'object',
    properties: {
      region: REGION,
      layout: {
        type: 'string',
        title: 'Layout',
        enum: ['sidebar', 'bar'],
        default: 'sidebar',
        'x-kn-order': 1,
      },
      openGroups: {
        type: 'string',
        title: 'Open groups',
        description: 'Which groups start open: every one, or the one holding the current page.',
        enum: ['all', 'current'],
        default: 'all',
        'x-kn-order': 2,
      },
    },
    required: ['region'],
    additionalProperties: false,
  },
  slots: [],
  testIds: {
    root: null,
    parts: [
      { id: 'nav-item-{key}', description: 'A link item.' },
      { id: 'nav-group-{key}', description: 'A group.' },
    ],
  },
  a11y: {
    pattern: 'navigation',
    keyboard: [{ keys: 'Enter', action: 'Opens a link or toggles a group.' }],
    notes: 'Groups are disclosure buttons; the current page is marked.',
  },
};

/** `kn.command-palette`: p2/22's palette. */
export const commandPaletteDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.command-palette',
  displayName: 'Command palette',
  description: "The search button and the palette over the pages, a region's items and favorites.",
  icon: 'search',
  propsSchema: {
    type: 'object',
    properties: { region: REGION },
    additionalProperties: false,
  },
  slots: [],
  testIds: {
    root: null,
    parts: [
      { id: 'command-palette', description: 'The palette dialog.' },
      { id: 'palette-input', description: 'Its search input.' },
    ],
  },
  a11y: {
    pattern: 'combobox',
    keyboard: [{ keys: 'Ctrl+K, Cmd+K', action: 'Opens the palette; arrows move, Enter opens, Escape closes.' }],
    notes: 'A dialog holding a combobox and its listbox.',
  },
};

/** `kn.outlet`: the router's page. */
export const outletDescriptor: ComponentDescriptor = {
  ...COMMON,
  key: 'kn.outlet',
  displayName: 'Page outlet',
  description:
    'Where the setup page renders, then the shell overlay rows. Only in core.chrome.setup, exactly once, never hidden.',
  icon: 'square',
  propsSchema: NO_PROPS,
  slots: [],
  testIds: NO_TEST_IDS,
  a11y: {
    pattern: 'region',
    keyboard: [],
    notes: 'The main landmark (id main), the target of "Skip to content".',
  },
};

export const CHROME_DESCRIPTORS: readonly ComponentDescriptor[] = [
  setupFrameDescriptor,
  brandDescriptor,
  breadcrumbDescriptor,
  shellSlotDescriptor,
  userMenuDescriptor,
  menuDescriptor,
  commandPaletteDescriptor,
  outletDescriptor,
];
