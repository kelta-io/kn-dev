// The vault's setup entries (kn-dev spec p3/05 C21): the record action on a tenant credential and
// the platform credentials block.
import type { ComponentDescriptor } from '@kn/sdk';
import type { SetupDescriptor } from './types.ts';

/** `core.credentials.test`: a confirmed test of a credential's stored secret (C15). */
export const credentialsTestDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_CREDENTIALS',
  key: 'core.credentials.test',
  displayName: 'Test credential',
  description:
    'Tests a stored credential after explicit confirmation by posting credential-tests, and shows the status and code; never displays the secret.',
  category: 'actions',
  icon: 'check-circle',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'credential-test-dialog',
    parts: [
      { id: 'credential-test-confirm', description: 'Confirms one test; disabled while pending.' },
      { id: 'credential-test-close', description: 'Closes without starting another test.' },
      { id: 'credential-test-result', description: "The test's status and code." },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog.' }],
    notes:
      "Returns focus to the record action menu; the result is a live status with its code, never the destination's answer.",
  },
};

/** `core.connectors.test`: a confirmed self-test of a vendor connector (kn-dev spec p10/16 R38). */
export const connectorTestDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_CONNECTORS',
  key: 'core.connectors.test',
  displayName: 'Test connector',
  description:
    "Tests a connector after explicit confirmation by posting connector-tests, and shows its credential, operation and inbound results; never displays a secret or the vendor's answer.",
  category: 'actions',
  icon: 'check-circle',
  version: '1.0.0',
  placements: ['record-action'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: {
    root: 'connector-test-dialog',
    parts: [
      { id: 'connector-test-confirm', description: 'Confirms one test; disabled while pending.' },
      { id: 'connector-test-close', description: 'Closes without starting another test.' },
      { id: 'connector-test-result', description: 'The credential, operation and inbound results.' },
    ],
  },
  a11y: {
    pattern: 'dialog',
    keyboard: [{ keys: 'Escape', action: 'Closes the dialog.' }],
    notes:
      "Returns focus to the record action menu; the result is a live status list of closed values, never the vendor's answer.",
  },
};

/** `kn.platform-credentials`: the platform's vault for a platform admin (C11). */
export const platformCredentialsDescriptor: ComponentDescriptor = {
  key: 'kn.platform-credentials',
  displayName: 'Platform credentials',
  description:
    "Lists, creates, edits, tests and deletes the platform's credentials (/api/admin/platform-credentials); the secret is write-only.",
  category: 'setup',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: { type: 'object', properties: {}, additionalProperties: false },
  events: [],
  slots: [],
  testIds: { root: null, parts: [] },
  a11y: {
    pattern: 'table',
    keyboard: [{ keys: 'Tab', action: 'Moves through the rows, the editor and their actions.' }],
    notes:
      'A labelled table and editor; the secret control is write-only (blank keeps the stored secret); loading, empty and error states are distinct, and an error has Retry.',
  },
};

const routeRef = { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' } as const;

/** `kn.credential-editor`: creates or edits one tenant or platform credential (C2–C4, C8, C11). */
export const credentialEditorDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_CREDENTIALS',
  key: 'kn.credential-editor',
  displayName: 'Credential editor',
  description:
    "Creates or edits one credential from its type's schemas, with a write-only secret (blank keeps it, Clear removes it), and tests or deletes it.",
  category: 'setup',
  icon: 'key-round',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      resource: {
        type: 'string',
        title: 'Resource',
        description: "A tenant's credentials or the platform's.",
        enum: ['credentials', 'platform-credentials'],
        default: 'credentials',
        'x-kn-order': 0,
      },
      id: {
        type: 'string',
        title: 'Credential',
        description: "The credential's id; a route binds it to a path parameter. Empty creates one.",
        'x-kn-bindable': true,
        'x-kn-order': 1,
      },
      listRoute: {
        type: 'string',
        title: 'List route',
        description: 'Opened after a delete or Cancel.',
        'x-kn-ref': routeRef,
        'x-kn-order': 2,
      },
      recordRoute: {
        type: 'string',
        title: 'Credential route',
        description: 'Opened with the new id after a create.',
        'x-kn-ref': routeRef,
        'x-kn-order': 3,
      },
    },
    required: ['resource'],
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'credential-editor',
    parts: [
      { id: 'credential-editor-form', description: 'The form: the type, name, labels, properties and secret.' },
      { id: 'credential-editor-save', description: 'Saves the credential.' },
      { id: 'credential-editor-clear-secret', description: 'Clears the stored secret on the next save.' },
      { id: 'credential-editor-notice', description: 'The outcome of the last save.' },
      { id: 'credential-editor-test', description: 'Opens the test dialog.' },
      { id: 'credential-editor-delete', description: 'Deletes the credential after a confirm.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves through the fields and the buttons; Enter on Save saves.' }],
    notes:
      'Every control is labelled; a secret control is a masked input that is never prefilled; an error is shown with the form.',
  },
};
