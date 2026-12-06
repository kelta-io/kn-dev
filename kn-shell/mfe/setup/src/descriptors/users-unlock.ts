import type { SetupDescriptor } from './types.ts';
export const usersUnlockDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.users.unlock',
  displayName: 'Unlock',
  description:
    "Clears the failed sign-in count and ends a lockout after confirmation; never changes the user's password.",
  category: 'actions',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'user-unlock-dialog',
    parts: [
      { id: 'user-unlock-confirm', description: 'Confirms one explicit unlock; disabled while pending.' },
      { id: 'user-unlock-close', description: 'Closes without submitting another command.' },
      { id: 'user-unlock-outcome', description: 'The unlock outcome: unlocked, or the account was not locked.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog.' }],
    notes: 'Returns focus to the record action menu; the outcome is a live status.',
  },
};
