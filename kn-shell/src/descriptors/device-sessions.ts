import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.device-sessions`: where the signed-in user is signed in, Sign out and Sign out everywhere else (kn-dev spec p8/03 R48). */
export const deviceSessionsDescriptor: ComponentDescriptor = {
  key: 'shell.device-sessions',
  displayName: 'Devices',
  description:
    "The signed-in user's device sessions: each app or browser with its platform, when it signed in and was last active, and This device; Sign out per device and Sign out everywhere else.",
  category: 'pages',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['route'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'device-sessions-page',
    parts: [
      { id: 'device-sessions-empty', description: 'Shown when the user is signed in nowhere.' },
      { id: 'device-sessions-error', description: 'Shown when the list could not be read.' },
      { id: 'device-sessions-table', description: "The user's sessions." },
      { id: 'device-sessions-everywhere', description: 'Asks to sign out of every other session.' },
      { id: 'device-sessions-everywhere-confirm', description: 'Confirms the sign-out everywhere else.' },
      { id: 'device-session-sign-out-confirm', description: "Confirms one session's sign-out." },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [{ keys: 'Escape', action: 'Closes the confirmation.' }],
    notes:
      "One h1, the page title; focus moves to it after navigation. Each confirmation is a WAI-ARIA alert dialog that returns focus to its opener; the raw user agent is the platform text's title.",
  },
};

/** `shell.device-approval`: approve or deny a device's sign-in by its user code (kn-dev spec p8/03 R49; RFC 8628 §3.3). */
export const deviceApprovalDescriptor: ComponentDescriptor = {
  key: 'shell.device-approval',
  displayName: 'Approve a device',
  description:
    "Approves or denies a device's sign-in to the signed-in user's account by the code it shows, prefilled from the code query parameter, with a warning to approve only a device the user holds.",
  category: 'pages',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['route'],
  surface: 'runtime',
  renderers: ['web'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {},
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'device-approval-page',
    parts: [
      { id: 'device-approval-warning', description: 'Approve only a device you are holding.' },
      { id: 'device-approval-code', description: 'The user code, prefilled from ?code=.' },
      { id: 'device-approval-approve', description: 'Approves the device.' },
      { id: 'device-approval-deny', description: 'Denies the device.' },
      { id: 'device-approval-error', description: 'An unknown or expired code, or a refusal.' },
      { id: 'device-approval-outcome', description: "The decision, with the client's name; a live status." },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [{ keys: 'Enter', action: 'Approves the code in the field.' }],
    notes: 'One h1, the page title; the outcome is a live status.',
  },
};
