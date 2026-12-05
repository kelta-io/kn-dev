import type { SetupDescriptor } from './types.ts';
export const usersSessionsDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.users.sessions',
  displayName: 'Sessions',
  description:
    "Lists a user's device sessions (the app, its user agent, when it signed in and was last active) and signs one out after confirmation (kn-dev spec p8/03 R50).",
  category: 'actions',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'user-sessions-dialog',
    parts: [
      { id: 'user-sessions-loading', description: 'Shown while the sessions are read.' },
      { id: 'user-sessions-read-error', description: 'The sessions could not be read.' },
      { id: 'user-sessions-empty', description: 'The user is signed in nowhere.' },
      { id: 'user-sessions-list', description: "The user's sessions, each with Sign out." },
      { id: 'user-sessions-effect', description: 'What a sign-out does, shown before the confirm.' },
      { id: 'user-sessions-confirm', description: 'Confirms one sign-out; disabled while pending.' },
      { id: 'user-sessions-close', description: 'Closes, or cancels the confirm, without another command.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog.' }],
    notes: 'Returns focus to the record action menu.',
  },
};

export const usersSignOutEverywhereDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.users.sign-out-everywhere',
  displayName: 'Sign out everywhere',
  description:
    'Signs a user out of every app, browser and device after confirmation, and shows how many sessions ended (kn-dev spec p8/03 R50).',
  category: 'actions',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'user-sign-out-everywhere-dialog',
    parts: [
      { id: 'user-sign-out-everywhere-confirm', description: 'Confirms the sign-out; disabled while pending.' },
      { id: 'user-sign-out-everywhere-close', description: 'Closes without another command.' },
      { id: 'user-sign-out-everywhere-outcome', description: 'How many sessions ended, a live status.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog.' }],
    notes: 'Returns focus to the record action menu; the outcome is a live status.',
  },
};
