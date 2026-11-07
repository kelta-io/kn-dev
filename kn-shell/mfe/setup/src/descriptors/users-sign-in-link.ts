import type { SetupDescriptor } from './types.ts';

/** `core.users.sign-in-link`: A record action on a user: mints a one-time sign-in link the admin hands over. */
export const usersSignInLinkDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.users.sign-in-link',
  displayName: 'Create sign-in link',
  description: 'A record action on a user: mints a one-time sign-in link the admin hands over.',
  category: 'actions',
  icon: 'link',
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
    root: 'sign-in-link-dialog',
    parts: [
      {
        id: 'sign-in-link-close',
        description: 'Closes the dialog.',
      },
      {
        id: 'sign-in-link-copy',
        description: 'Copies the link.',
      },
      {
        id: 'sign-in-link-url',
        description: 'The minted link.',
      },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [
      {
        keys: 'Escape',
        action: 'Closes the dialog.',
      },
    ],
    notes: 'A WAI-ARIA dialog that returns focus to the More actions menu.',
  },
};
