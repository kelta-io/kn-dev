import type { SetupDescriptor } from './types.ts';

/** `core.auth-methods.mfa-rule` (kn-dev spec p5/05 C14): a sign-in method's MFA rule as a choice. */
export const authMethodsMfaRuleDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.auth-methods.mfa-rule',
  displayName: 'MFA rule',
  description:
    "Edits a sign-in method's mfa rule: never, always or only for chosen profiles, and on an oidc method the identity provider's second factors to accept. Placed in a record form or named by a config editor's fieldEditors.",
  category: 'setup',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      field: {
        type: 'string',
        title: 'Field',
        description: 'The JSON field that holds the rule.',
        default: 'mfa',
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'mfa-rule',
    parts: [
      { id: 'mfa-rule-never', description: 'No second factor.' },
      { id: 'mfa-rule-always', description: 'A second factor for every user of the method.' },
      { id: 'mfa-rule-profiles', description: 'Only for the chosen profiles.' },
      { id: 'mfa-rule-profile-list', description: "The tenant's profiles by name, each a checkbox." },
      { id: 'mfa-rule-profiles-error', description: 'The profiles could not be read; Retry reads them again.' },
      { id: 'mfa-rule-accept-amr', description: "On an oidc method: the provider's second factors to accept." },
      { id: 'mfa-rule-unknown', description: 'Outside a record form, or the field is not on the collection.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [
      { keys: 'Arrow keys', action: 'Move through the choice.' },
      { keys: 'Space', action: 'Toggles a profile or a provider factor.' },
    ],
    notes: "A fieldset with a legend; the server's refusal shows below it as an alert.",
  },
};
