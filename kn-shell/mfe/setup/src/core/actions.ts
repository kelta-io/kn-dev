// The users' record actions `core.users.sign-in-link` (spec p1/11 → Page components; finding 19)
// and `core.users.api-tokens` (spec p2/01 → Shell), exposed by the setup bundle (spec p2/09a). It carries the bundle's messages: the shell registers
// them when it loads the action, before the record page shows its label.
import type { RecordAction } from '@kn/blocks';
import type { Messages } from '@kn/ui';
import { CollectionDeleteDialog } from '../blocks/pages/collections/actions.tsx';
import { DeadLetterDiscardDialog, DeadLetterReplayDialog } from '../blocks/pages/modules/deadLetters.tsx';
import { ProfileCopyAction, ProfileEditAction } from '../blocks/pages/profiles/actions.tsx';
import { SETUP_MESSAGES } from '../i18n.ts';
import { ConnectedAppGrantsDialog, ConnectedAppSecretsDialog } from './connectedApps.tsx';
import { ConnectorTestDialog } from './connectorTest.tsx';
import { CredentialTestRecordDialog } from './credentialTest.tsx';
import { UserSessionsDialog, UserSignOutEverywhereDialog } from './deviceSessions.tsx';
import { UserMfaDialog } from './mfa.tsx';
import { SignInLinkDialog } from './signInLink.tsx';
import { UserUnlockDialog } from './unlock.tsx';
import { UserApiTokensDialog } from './userApiTokens.tsx';
import { UserEmailVerificationDialog, UserInvitationDialog, UserPasswordResetDialog } from './userDelivery.tsx';

export const signInLinkAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.sign-in-link',
  labelKey: 'core.signInLink.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: SignInLinkDialog,
  messages: SETUP_MESSAGES,
};

export const userApiTokensAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.api-tokens',
  labelKey: 'core.apiTokens.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: UserApiTokensDialog,
  messages: SETUP_MESSAGES,
};

/** Backend eligibility and OIDC enforcement remain authoritative. */
export const userInvitationAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.invite',
  labelKey: 'core.userDelivery.inviteAction',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: UserInvitationDialog,
  messages: SETUP_MESSAGES,
};
export const userPasswordResetAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.reset-password',
  labelKey: 'core.userDelivery.resetAction',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: UserPasswordResetDialog,
  messages: SETUP_MESSAGES,
};
/**
 * `core.users.verify-email` (kn-dev spec p5/03 → The account page): mails the user a verification
 * link. Shown while the user's email is not verified; the issuer decides who is eligible.
 */
export const userEmailVerificationAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.verify-email',
  labelKey: 'core.userDelivery.verifyAction',
  visible: ({ permissions, record }) =>
    permissions.systemPermissions.MANAGE_USERS === true &&
    (record.attributes.emailVerifiedAt === null ||
      record.attributes.emailVerifiedAt === undefined ||
      record.attributes.emailVerifiedAt === ''),
  Dialog: UserEmailVerificationDialog,
  messages: SETUP_MESSAGES,
};
/** `core.users.unlock` (kn-dev spec p5/04 C12): ends a sign-in lockout; the issuer decides. */
export const userUnlockAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.unlock',
  labelKey: 'core.unlock.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: UserUnlockDialog,
  messages: SETUP_MESSAGES,
};
/**
 * `core.users.mfa` (kn-dev spec p5/05 C13): a user's second factor, and its reset after a confirm;
 * the issuer decides, including a fresh sign-in first.
 */
export const userMfaAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.mfa',
  labelKey: 'core.mfa.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: UserMfaDialog,
  messages: SETUP_MESSAGES,
};
/**
 * `core.users.sessions` (kn-dev spec p8/03 R50): a user's device sessions, and one's sign-out
 * after a confirm; the issuer decides.
 */
export const userSessionsAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.sessions',
  labelKey: 'core.deviceSessions.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: UserSessionsDialog,
  messages: SETUP_MESSAGES,
};
/** `core.users.sign-out-everywhere` (kn-dev spec p8/03 R50): every session of a user ends, after a confirm. */
export const userSignOutEverywhereAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.sign-out-everywhere',
  labelKey: 'core.signOutEverywhere.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: UserSignOutEverywhereDialog,
  messages: SETUP_MESSAGES,
};

// The setup screens' record actions (spec p2/41), placed by `actions` on `kn.record-detail`. The
// server stays the authority; `visible` only hides what the caller's grants refuse.

/** `core.collections.delete`: the confirmed delete of a collection, forced after a cascade warning. */
export const collectionDeleteAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.collections.delete',
  labelKey: 'core.collection.delete',
  visible: ({ permissions }) => permissions.systemPermissions.CUSTOMIZE_APPLICATION === true,
  Dialog: CollectionDeleteDialog,
  messages: SETUP_MESSAGES,
};

/** `core.profiles.edit`: a profile's name and description; a built-in profile is not edited. */
export const profileEditAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.profiles.edit',
  labelKey: 'core.profiles.editAction',
  visible: ({ permissions, record }) =>
    permissions.systemPermissions.MANAGE_USERS === true && record.attributes.isSystem !== true,
  Dialog: ProfileEditAction,
  messages: SETUP_MESSAGES,
};

/** `core.profiles.copy`: a new profile with this one's grants, then its record route. */
export const profileCopyAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.profiles.copy',
  labelKey: 'core.profiles.copy',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: ProfileCopyAction,
  messages: SETUP_MESSAGES,
};

/**
 * `core.credentials.test` (kn-dev spec p3/05 C15, C21): a confirmed test of the credential's stored
 * secret, showing its status and code. Testing needs `MANAGE_CREDENTIALS`; a PAT may test.
 */
export const credentialTestAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.credentials.test',
  labelKey: 'core.credentialTest.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_CREDENTIALS === true,
  Dialog: CredentialTestRecordDialog,
  messages: SETUP_MESSAGES,
};

/**
 * `core.connectors.test` (kn-dev spec p10/16 R38): a confirmed self-test of a connector, showing
 * its credential, operation and inbound parts. It needs `MANAGE_CONNECTORS`; a PAT may test.
 */
export const connectorTestAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.connectors.test',
  labelKey: 'core.connectorTest.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_CONNECTORS === true,
  Dialog: ConnectorTestDialog,
  messages: SETUP_MESSAGES,
};

/**
 * `core.modules.dead-letter-replay` and `core.modules.dead-letter-discard` (kn-dev spec p4/09 C16):
 * a module's dead letter delivered again, or deleted, after a confirm. Both need `MANAGE_MODULES`.
 */
export const deadLetterReplayAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.modules.dead-letter-replay',
  labelKey: 'setup.modules.deadLetter.replay',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_MODULES === true,
  Dialog: DeadLetterReplayDialog,
  messages: SETUP_MESSAGES,
};

export const deadLetterDiscardAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.modules.dead-letter-discard',
  labelKey: 'setup.modules.deadLetter.discard',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_MODULES === true,
  Dialog: DeadLetterDiscardDialog,
  messages: SETUP_MESSAGES,
};

/**
 * `core.connected-apps.secrets` and `core.connected-apps.grants` (kn-dev spec p5/08 C26): an app's
 * secrets and grants, through the issuer. Both need `MANAGE_CONNECTED_APPS`; a public app has no
 * secret (C6 `PUBLIC_CLIENT`), so its secrets action is hidden.
 */
export const connectedAppSecretsAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.connected-apps.secrets',
  labelKey: 'core.connectedApps.secretsAction',
  visible: ({ permissions, record }) =>
    permissions.systemPermissions.MANAGE_CONNECTED_APPS === true && record.attributes.clientType !== 'public',
  Dialog: ConnectedAppSecretsDialog,
  messages: SETUP_MESSAGES,
};

export const connectedAppGrantsAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.connected-apps.grants',
  labelKey: 'core.connectedApps.grantsAction',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_CONNECTED_APPS === true,
  Dialog: ConnectedAppGrantsDialog,
  messages: SETUP_MESSAGES,
};
