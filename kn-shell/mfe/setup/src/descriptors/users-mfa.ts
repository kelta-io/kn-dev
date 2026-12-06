import type { SetupDescriptor } from './types.ts';
export const usersMfaDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.users.mfa',
  displayName: 'Two-factor authentication',
  description:
    "Shows a user's second factor (set up on, last used, recovery codes left, a lockout) and resets it after confirmation; the issuer may ask for a fresh sign-in first.",
  category: 'actions',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'user-mfa-dialog',
    parts: [
      { id: 'user-mfa-loading', description: 'Shown while the factor is read.' },
      { id: 'user-mfa-read-error', description: 'The factor could not be read.' },
      {
        id: 'user-mfa-status',
        description: 'Not set up, or the enrolled factor: set up on, last used, codes left, locked until.',
      },
      { id: 'user-mfa-reset', description: 'Asks, then confirms one explicit reset; disabled while pending.' },
      { id: 'user-mfa-effect', description: 'What a reset does, shown before the confirm.' },
      { id: 'user-mfa-close', description: 'Closes, or cancels the confirm, without another command.' },
      { id: 'user-mfa-outcome', description: 'The reset outcome, a live status.' },
      { id: 'user-mfa-reauthenticate', description: 'The issuer asks for a fresh sign-in before a reset.' },
      { id: 'user-mfa-sign-in', description: 'Signs in again and comes back to the record.' },
      {
        id: 'user-mfa-reset-password',
        description: 'After a reset: also sends an admin password reset; disabled while pending.',
      },
      { id: 'user-mfa-password-queued', description: 'The password reset was queued; never proof of delivery.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog.' }],
    notes: 'Returns focus to the record action menu; outcomes are live statuses.',
  },
};
