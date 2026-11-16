import type { SetupDescriptor } from './types.ts';
export const usersInviteDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.users.invite',
  displayName: 'Invite user',
  description: 'Queues a first-password invitation after explicit confirmation; never displays a secret URL.',
  category: 'actions',
  icon: 'mail',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'user-invite-dialog',
    parts: [
      { id: 'user-delivery-confirm', description: 'Confirms one explicit command; disabled while pending.' },
      { id: 'user-delivery-close', description: 'Closes without submitting another command.' },
      { id: 'user-delivery-queued', description: 'Opaque queued outcome, never an email-delivery confirmation.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog.' }],
    notes: 'Returns focus to the record action menu; queued outcome is a live status.',
  },
};
