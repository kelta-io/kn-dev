import type { ComponentDescriptor } from '@kn/sdk';

/** `shell.change-password`: The signed-in user changes their own password through the issuer. */
export const changePasswordDescriptor: ComponentDescriptor = {
  key: 'shell.change-password',
  displayName: 'Change password',
  description: 'The signed-in user changes their own password through the issuer.',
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
    root: 'change-password-page',
    parts: [
      {
        id: 'password-changed',
        description: 'The confirmation after a change.',
      },
      {
        id: 'password-save',
        description: 'Submits the new password.',
      },
    ],
  },
  a11y: {
    pattern: 'none',
    keyboard: [
      {
        keys: 'Enter',
        action: 'Submits the form.',
      },
    ],
    notes:
      'One h1, the page title; focus moves to it after navigation. Errors are announced and linked to their inputs.',
  },
};
