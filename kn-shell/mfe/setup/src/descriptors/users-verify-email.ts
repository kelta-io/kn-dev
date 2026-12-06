import type { SetupDescriptor } from './types.ts';
/** `core.users.verify-email` (kn-dev spec p5/03 → The account page). */
export const usersVerifyEmailDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.users.verify-email',
  displayName: 'Send verification email',
  description:
    'Queues a verification email for a user whose address is not verified, after explicit confirmation; never displays the link.',
  category: 'actions',
  icon: 'mail-check',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'user-verify-email-dialog',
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
