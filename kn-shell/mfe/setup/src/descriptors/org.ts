// The provider console's provisioning block (kn-dev spec p9/13 R16).
import type { SetupDescriptor } from './types.ts';

/** `core.org-node-provision`: a new node below a parent, from a template, in one command. */
export const orgNodeProvisionDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_ORG_TREE',
  key: 'core.org-node-provision',
  displayName: 'Add a node from a template',
  description:
    "Creates a node below parent from a template in one POST /api/org-node-provisions: offers only the templates whose node type may sit below the parent's type; takes the name, description, template, external key and, when the template names an admin profile and the caller holds MANAGE_USERS, the first admin. A 201 opens nodeRoute with the new node's id; each refusal shows at its field; a lost answer is never sent again. Without MANAGE_ORG_TREE it reads nothing.",
  category: 'setup',
  icon: 'network',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      parent: {
        type: 'string',
        title: 'Parent node',
        description: "The id of the node the new one goes below, usually the route's id.",
        'x-kn-bindable': true,
        'x-kn-order': 0,
      },
      nodeRoute: {
        type: 'string',
        title: 'Node page',
        description: "The route a created node opens, with the node's id as its id parameter.",
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 1,
      },
    },
    required: ['parent'],
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'org-node-provision',
    parts: [
      { id: 'org-node-provision-name', description: "The new node's name." },
      { id: 'org-node-provision-description', description: "The new node's description." },
      { id: 'org-node-provision-template', description: 'The templates the parent may take.' },
      { id: 'org-node-provision-external-key', description: 'The external key; only the root sets one.' },
      { id: 'org-node-provision-admin', description: "The first admin's fields, when the template names a profile." },
      { id: 'org-node-provision-admin-email', description: "The first admin's email." },
      { id: 'org-node-provision-admin-first-name', description: "The first admin's first name." },
      { id: 'org-node-provision-admin-last-name', description: "The first admin's last name." },
      { id: 'org-node-provision-submit', description: 'Sends the one provision.' },
      { id: 'org-node-provision-form-error', description: 'A refusal with no field of its own.' },
      { id: 'org-node-provision-status', description: 'The live region: created, or a lost answer.' },
      { id: 'org-node-provision-none', description: 'No template may go below the parent.' },
      { id: 'org-node-provision-error', description: 'The templates could not be read; Retry reads them again.' },
      { id: 'org-node-provision-loading', description: 'The templates are being read.' },
      { id: 'org-node-provision-not-allowed', description: 'The caller lacks MANAGE_ORG_TREE.' },
      { id: 'org-node-provision-no-parent', description: 'No parent is bound.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves through the fields and the Add button.' }],
    notes:
      'Each field is labelled and a refusal is tied to its field with role alert; the outcome is announced in a polite status region.',
  },
};

/** `core.org-node-invite`: a person invited by email to a node in reach, with a profile, in one command. */
export const orgNodeInviteDescriptor: SetupDescriptor = {
  authorPermission: 'MANAGE_USERS',
  key: 'core.org-node-invite',
  displayName: 'Invite a person to a node',
  description:
    "Invites a person by email to a node in the caller's reach with a profile, in one POST /api/org-node-invitations (kn-dev spec p9/07 R20): the node is searched by name among the nodes the caller lists, the profile is one of GET /api/assignable-profiles. A 202 opens personRoute with the invited user's id; each refusal shows at its field; a lost answer is never sent again. Without MANAGE_USERS it reads nothing.",
  category: 'setup',
  icon: 'mail',
  version: '1.0.0',
  placements: ['view'],
  codeExport: null,
  propsSchema: {
    type: 'object',
    properties: {
      personRoute: {
        type: 'string',
        title: 'Person page',
        description: "The route an invitation opens, with the invited user's id as its id parameter.",
        'x-kn-ref': { type: 'ui-routes', by: 'key', scope: 'tenant', onDelete: 'restrict' },
        'x-kn-order': 0,
      },
    },
    additionalProperties: false,
  },
  events: [],
  slots: [],
  testIds: {
    root: 'org-node-invite',
    parts: [
      { id: 'org-node-invite-email', description: "The person's email." },
      { id: 'org-node-invite-first-name', description: 'Their first name, used only for a new account.' },
      { id: 'org-node-invite-last-name', description: 'Their last name, used only for a new account.' },
      { id: 'org-node-invite-user-type', description: 'A member or a portal user, used only for a new account.' },
      { id: 'org-node-invite-org-node', description: 'The node, searched by name among the nodes in reach.' },
      { id: 'org-node-invite-profile', description: 'The profiles the caller may grant.' },
      { id: 'org-node-invite-submit', description: 'Sends the one invitation.' },
      { id: 'org-node-invite-form-error', description: 'A refusal with no field of its own.' },
      { id: 'org-node-invite-status', description: 'The live region: sent, or a lost answer.' },
      { id: 'org-node-invite-error', description: 'The profiles could not be read; Retry reads them again.' },
      { id: 'org-node-invite-loading', description: 'The profiles are being read.' },
      { id: 'org-node-invite-not-allowed', description: 'The caller lacks MANAGE_USERS.' },
    ],
  },
  a11y: {
    pattern: 'form',
    keyboard: [{ keys: 'Tab', action: 'Moves through the fields and the Invite button.' }],
    notes:
      'Each field is labelled and a refusal is tied to its field with role alert; the node is a combobox; the outcome is announced in a polite status region.',
  },
};
