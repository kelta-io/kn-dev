import type { ComponentDescriptorProp } from '@kn/sdk';
import type { SetupDescriptor } from './types.ts';

// The modules pages' blocks and record actions (kn-dev spec p4/09 Annex B). A setup screen is a view
// of blocks, so each job no generic block does is one block a view places: route names are
// `x-kn-ref` props, an install or a version is a bindable id a route fills, and every entry needs
// `MANAGE_MODULES` to place (C18). Test ids are the acceptance cases'.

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

const AUTHOR = 'MANAGE_MODULES';

const routeRef = { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' } as const;

const route = (title: string, order: number, description: string): ComponentDescriptorProp => ({
  type: 'string',
  title,
  description,
  'x-kn-ref': routeRef,
  'x-kn-order': order,
});

const routes = (
  order: number,
  properties: Readonly<Record<string, ComponentDescriptorProp>>,
): ComponentDescriptorProp => ({
  type: 'object',
  title: 'Routes',
  description: 'The routes the block opens, by name.',
  properties,
  additionalProperties: false,
  'x-kn-order': order,
});

const bound = (title: string, order: number, description: string): ComponentDescriptorProp => ({
  type: 'string',
  title,
  description,
  'x-kn-bindable': true,
  'x-kn-order': order,
});

const DIALOG_A11Y: SetupDescriptor['a11y'] = {
  pattern: 'alertdialog',
  keyboard: [{ keys: 'Escape', action: 'Closes the dialog without a change.' }],
  notes: 'A WAI-ARIA alert dialog naming its target as the server returned it (R19); focus returns to the menu.',
};

/** `kn.module-versions`: the module versions of one store, with fetch or register by URL (C8). */
export const moduleVersionsDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.module-versions',
  icon: 'puzzle',
  displayName: 'Module versions',
  description:
    'The module versions of the tenant (its own and the registry’s) or of the platform registry, grouped by module, newest first. Fetches or registers a version by its manifest URL; installs, upgrades, deletes, withdraws and restores a version after a confirm.',
  authorPermission: AUTHOR,
  propsSchema: {
    type: 'object',
    properties: {
      scope: {
        type: 'string',
        title: 'Scope',
        description:
          '`tenant`: the versions the tenant may install. `platform`: the registry, which answers only a platform admin.',
        enum: ['tenant', 'platform'],
        'x-kn-order': 1,
      },
      routes: routes(2, {
        install: route('Install plan route', 1, 'Opened with `{version}` for a version the tenant has not installed.'),
        upgrade: route('Upgrade plan route', 2, 'Opened with `{id, version}` for a version above the installed one.'),
        version: route('Version route', 3, 'Opened with `{id}` from a registry version.'),
      }),
    },
    required: ['scope'],
    additionalProperties: false,
  },
  testIds: {
    root: 'module-versions',
    parts: [
      { id: 'module-group-{moduleId}', description: 'The versions of one module.' },
      { id: 'module-version-confirm', description: 'Confirms a delete, a withdraw or a restore.' },
      {
        id: 'module-version-{versionId}',
        description:
          'One version. Its controls add a suffix: `-install`, `-upgrade`, `-installed`, `-delete`, `-withdraw`, `-restore`, `-withdrawn`.',
      },
      {
        id: 'module-versions-disclosure',
        description: "What a registered version's UI can reach, as the server wrote it.",
      },
      { id: 'module-versions-empty', description: 'Shown with no version.' },
      { id: 'module-versions-fetch', description: 'Fetches or registers the version.' },
      { id: 'module-versions-fetch-error', description: 'Why the fetch was refused.' },
      { id: 'module-versions-sha256', description: "The manifest's optional digest." },
      { id: 'module-versions-url', description: "The manifest's URL." },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the form, the versions and their actions; Enter in the form fetches.' },
    ],
    notes:
      'A labelled form above a list per module; a refusal is an alert at its field; every change confirms in an alert dialog naming the version.',
  },
};

/** `kn.module-plan`: the plan of an install, an upgrade or an uninstall, and its consent (C9, C10). */
export const modulePlanDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.module-plan',
  icon: 'shield',
  displayName: 'Module plan',
  description:
    'Plans an install, an upgrade or an uninstall and shows every section of the plan as the server stated it. Applies it only through a consent dialog that names the module and sends the reviewed digest.',
  authorPermission: AUTHOR,
  propsSchema: {
    type: 'object',
    properties: {
      operation: {
        type: 'string',
        title: 'Operation',
        description: 'What is planned; a route binds it to a literal parameter.',
        enum: ['install', 'upgrade', 'uninstall'],
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      version: bound('Version', 2, 'The module version to install or upgrade to; a route binds it.'),
      install: bound('Install', 3, 'The install to upgrade or uninstall; a route binds it.'),
      routes: routes(4, {
        done: route('Module route', 1, 'Opened with `{id}` after an install or an upgrade.'),
        list: route('List route', 2, 'Opened after an uninstall.'),
      }),
    },
    required: ['operation'],
    additionalProperties: false,
  },
  testIds: {
    root: 'module-plan',
    parts: [
      { id: 'consent-accept', description: 'The consent checkbox; never checked by default.' },
      { id: 'consent-allow-destructive', description: 'Allows the destructive steps.' },
      { id: 'consent-cancel', description: 'Closes the dialog without a change.' },
      { id: 'consent-confirm', description: 'Applies the reviewed plan.' },
      { id: 'consent-dialog', description: 'The consent dialog.' },
      { id: 'consent-error', description: 'Why the apply was refused.' },
      { id: 'consent-target', description: 'The module and version, as the server named them.' },
      { id: 'module-plan-blocker-{code}', description: 'One blocker.' },
      { id: 'module-plan-blockers', description: 'The blockers.' },
      { id: 'module-plan-capabilities', description: 'The capabilities the module adds.' },
      { id: 'module-plan-changed', description: 'Says the plan changed since it was reviewed.' },
      { id: 'module-plan-credentials', description: 'The credentials the module reads.' },
      { id: 'module-plan-destructive', description: 'The destructive steps.' },
      { id: 'module-plan-egress', description: 'The hosts the module may call.' },
      { id: 'module-plan-empty', description: 'Says nothing would change.' },
      { id: 'module-plan-error', description: 'Why the plan failed.' },
      { id: 'module-plan-grants', description: 'The access the module gets.' },
      { id: 'module-plan-package', description: 'The package steps, and the rows kept.' },
      { id: 'module-plan-remove-data', description: "On an uninstall: removes the module's data." },
      { id: 'module-plan-requires', description: 'The ports the module requires.' },
      { id: 'module-plan-review', description: 'Opens the consent dialog; disabled while the plan is blocked.' },
      { id: 'module-plan-routes', description: 'The routes the module serves.' },
      { id: 'module-plan-settings', description: "The module's settings." },
      { id: 'module-plan-summary', description: 'The module, its versions, source, base URL and author.' },
      { id: 'module-plan-ui', description: "How the module's UI runs, and its disclosure." },
      { id: 'module-plan-warning-{code}', description: 'One warning.' },
      { id: 'module-plan-warnings', description: 'The warnings.' },
      { id: 'module-plan-widened', description: 'What an upgrade widens.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [
      { keys: 'Tab', action: 'Moves through the plan and, in the dialog, its checkboxes and buttons.' },
      { keys: 'Escape', action: 'Closes the consent dialog without a change.' },
    ],
    notes:
      'Each section is a labelled region; the consent dialog traps focus, names its target as text, and its confirm is disabled until the consent checkbox is checked.',
  },
};

/** `kn.module-header`: an install's status and lifecycle controls (C11). */
export const moduleHeaderDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.module-header',
  icon: 'puzzle',
  displayName: 'Module header',
  description:
    'An installed module’s name, version, status and last error, with Disable, Enable, Check health, Upgrade and Uninstall. Re-reads the install while a lifecycle notice is undelivered.',
  authorPermission: AUTHOR,
  propsSchema: {
    type: 'object',
    properties: {
      install: bound('Install', 1, "The install's id; a route binds it."),
      routes: routes(2, {
        upgrade: route('Upgrade plan route', 1, 'Opened with `{id, version}` for the chosen version.'),
        uninstall: route('Uninstall plan route', 2, 'Opened with `{id}`.'),
        list: route('List route', 3, 'The modules list.'),
      }),
    },
    required: ['install'],
    additionalProperties: false,
  },
  testIds: {
    root: 'module-header',
    parts: [
      { id: 'module-check-health', description: 'Checks the module’s health.' },
      { id: 'module-disable', description: 'Disables the module after a confirm.' },
      { id: 'module-enable', description: 'Enables the module, or retries a failed install, after a confirm.' },
      { id: 'module-health', description: 'Shown while the module is degraded.' },
      { id: 'module-health-result', description: 'The health check’s answer.' },
      { id: 'module-last-error', description: 'Why the install failed or is degraded.' },
      { id: 'module-status', description: "The install's status." },
      { id: 'module-toggle-confirm', description: 'Confirms the enable or disable.' },
      { id: 'module-toggle-dialog', description: 'The enable or disable confirmation.' },
      { id: 'module-toggle-error', description: 'Why the change was refused, with its blockers.' },
      { id: 'module-toggle-target', description: 'The module, as the server named it.' },
      { id: 'module-uninstall', description: 'Opens the uninstall plan.' },
      { id: 'module-upgrade', description: 'Lists the versions above the installed one.' },
      { id: 'module-upgrade-none', description: 'Shown with no higher version.' },
      { id: 'module-upgrade-{versionId}', description: 'Opens the upgrade plan to that version.' },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [{ keys: 'Tab', action: 'Moves through the actions.' }],
    notes:
      'The status is a badge with text; a health answer and a refusal are announced; enable and disable confirm in an alert dialog naming the module.',
  },
};

/** `kn.module-contents`: one section of what a module version declares (C12). */
export const moduleContentsDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.module-contents',
  icon: 'list',
  displayName: 'Module contents',
  description:
    'One section of what a module version declares, from its manifest and package: access, actions, jobs, subscriptions, events, routes, ports, extensions, UI or files.',
  authorPermission: AUTHOR,
  propsSchema: {
    type: 'object',
    properties: {
      section: {
        type: 'string',
        title: 'Section',
        enum: ['access', 'actions', 'jobs', 'subscriptions', 'events', 'routes', 'ports', 'extensions', 'ui', 'files'],
        'x-kn-order': 1,
      },
      install: bound('Install', 2, "An install's id: the section is of the version it runs. A route binds it."),
      version: bound('Version', 3, "A module version's id, instead of an install. A route binds it."),
      scope: {
        type: 'string',
        title: 'Scope',
        description: 'Where `version` is read: the tenant’s versions, or the platform registry.',
        enum: ['tenant', 'platform'],
        default: 'tenant',
        'x-kn-order': 4,
      },
    },
    required: ['section'],
    additionalProperties: false,
  },
  testIds: {
    root: null,
    parts: [
      {
        id: 'module-contents-{section}',
        description:
          'The section. An entry adds `-<key>`; `-empty` is shown when the version declares nothing for the section.',
      },
      { id: 'module-route-url-{key}', description: "A route's public URL." },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [],
    notes: 'A titled region holding a list; loading, empty and error states are distinct.',
  },
};

/** `kn.module-settings`: an install's settings, from the package's definitions (C12). */
export const moduleSettingsDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.module-settings',
  icon: 'settings',
  displayName: 'Module settings',
  description:
    'The settings an installed module defines, each with a control from its schema, the install’s value or the default, and the resolved values. Save sends the whole settings object.',
  authorPermission: AUTHOR,
  propsSchema: {
    type: 'object',
    properties: { install: bound('Install', 1, "The install's id; a route binds it.") },
    required: ['install'],
    additionalProperties: false,
  },
  testIds: {
    root: 'module-settings',
    parts: [
      { id: 'module-setting-error-{key}', description: 'Why a setting was refused.' },
      { id: 'module-setting-{key}', description: 'One setting and its control.' },
      { id: 'module-settings-empty', description: 'Shown when the module defines no setting.' },
      { id: 'module-settings-save', description: 'Saves the settings.' },
      { id: 'module-settings-saved', description: 'Says the settings were saved.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves through the controls and Save.' }],
    notes: 'Every control is labelled from its definition; a refusal is an alert at its setting.',
  },
};

/** `kn.module-resources`: the rows an install's package wrote (C12, C15). */
export const moduleResourcesDescriptor: SetupDescriptor = {
  ...BLOCK,
  key: 'kn.module-resources',
  icon: 'box',
  displayName: 'Module resources',
  description:
    'The configuration rows an installed module’s package wrote, by type and key, each with whether the module created or adopted it and whether the tenant changed it.',
  authorPermission: AUTHOR,
  propsSchema: {
    type: 'object',
    properties: {
      install: bound('Install', 1, "The install's id; a route binds it."),
      routes: routes(2, { item: route('Item route', 1, 'Opened with `{type, key}` from a row.') }),
    },
    required: ['install'],
    additionalProperties: false,
  },
  testIds: {
    root: 'module-resources',
    parts: [
      {
        id: 'module-resource-{row}',
        description:
          'One row, `<type>-<key>`. `-ownership` says whether the module created or adopted it; `-modified` shows when the tenant changed it.',
      },
      { id: 'module-resources-empty', description: 'Shown when the package wrote no row.' },
    ],
  },
  a11y: {
    pattern: 'table',
    keyboard: [{ keys: 'Tab', action: 'Moves through the rows and their links.' }],
    notes: 'A labelled table; loading, empty and error states are distinct.',
  },
};

/** `core.modules.dead-letter-replay`: delivers a dead letter again (C16). */
export const deadLetterReplayDescriptor: SetupDescriptor = {
  ...ACTION,
  key: 'core.modules.dead-letter-replay',
  icon: 'refresh',
  displayName: 'Replay dead letter',
  description:
    'A record action on a module’s dead letter: confirms with the event type and event id, then delivers the event again and returns to the module.',
  authorPermission: AUTHOR,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  testIds: {
    root: 'dead-letter-replay',
    parts: [
      { id: 'dead-letter-replay-confirm', description: 'Confirms the replay.' },
      { id: 'dead-letter-replay-error', description: 'Why the replay was refused.' },
    ],
  },
  a11y: DIALOG_A11Y,
};

/** `core.modules.dead-letter-discard`: deletes a dead letter (C16). */
export const deadLetterDiscardDescriptor: SetupDescriptor = {
  ...ACTION,
  key: 'core.modules.dead-letter-discard',
  icon: 'trash',
  displayName: 'Discard dead letter',
  description:
    'A record action on a module’s dead letter: confirms with the event type and event id, then deletes the letter and returns to the module.',
  authorPermission: AUTHOR,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  testIds: {
    root: 'dead-letter-discard',
    parts: [{ id: 'dead-letter-discard-confirm', description: 'Confirms the discard.' }],
  },
  a11y: DIALOG_A11Y,
};
