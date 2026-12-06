import type { SetupDescriptor } from './types.ts';

const DIALOG_A11Y: SetupDescriptor['a11y'] = {
  pattern: 'dialog',
  keyboard: [
    {
      keys: 'Escape',
      action: 'Closes the dialog.',
    },
  ],
  notes: 'A WAI-ARIA dialog that returns focus to the More actions menu.',
};

/** `core.connected-apps.secrets` (kn-dev spec p5/08 C26): an app's client secrets. */
export const connectedAppsSecretsDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_CONNECTED_APPS',
  key: 'core.connected-apps.secrets',
  displayName: "Connected app's secrets",
  description:
    'A record action on a connected app: lists, creates and deletes its client secrets; a new secret is shown once.',
  category: 'actions',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'connected-app-secrets-dialog',
    parts: [
      {
        id: 'connected-app-secret-create',
        description: 'Opens the create form.',
      },
      {
        id: 'connected-app-secret-create-submit',
        description: 'Creates a secret.',
      },
      {
        id: 'connected-app-secret-created',
        description: 'The new secret, shown once, with its copy button.',
      },
      {
        id: 'connected-app-secret-delete-confirm',
        description: 'Confirms the delete of a secret.',
      },
      {
        id: 'connected-app-secrets-close',
        description: 'Closes the dialog.',
      },
      {
        id: 'connected-app-secrets-empty',
        description: 'Shown when the app has no secret.',
      },
      {
        id: 'connected-app-secrets-table',
        description: "The app's secrets, oldest first.",
      },
    ],
  },
  a11y: DIALOG_A11Y,
};

/** `core.connected-apps.grants` (kn-dev spec p5/08 C26): an app's grants. */
export const connectedAppsGrantsDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_CONNECTED_APPS',
  key: 'core.connected-apps.grants',
  displayName: "Connected app's grants",
  description: 'A record action on a connected app: lists its grants, newest first, and revokes one after a confirm.',
  category: 'actions',
  icon: 'shield',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'connected-app-grants-dialog',
    parts: [
      {
        id: 'connected-app-grants-active',
        description: 'Shows only the active grants.',
      },
      {
        id: 'connected-app-grant-revoke-confirm',
        description: 'Confirms the revoke of a grant.',
      },
      {
        id: 'connected-app-grants-close',
        description: 'Closes the dialog.',
      },
      {
        id: 'connected-app-grants-empty',
        description: 'Shown when the app has no grant.',
      },
      {
        id: 'connected-app-grants-more',
        description: 'Loads the next page of grants.',
      },
      {
        id: 'connected-app-grants-table',
        description: "The app's grants, newest first.",
      },
    ],
  },
  a11y: DIALOG_A11Y,
};
