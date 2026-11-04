// The users' record actions `core.users.sign-in-link` (spec p1/11 → Page components; finding 19)
// and `core.users.api-tokens` (spec p2/01 → Shell), exposed by the setup bundle (spec p2/09a). It carries the bundle's messages: the shell registers
// them when it loads the action, before the record page shows its label.
import type { RecordAction } from '@kn/shell-api';
import type { Messages } from '@kn/ui';
import { SETUP_MESSAGES } from '../messages.ts';
import { SignInLinkDialog } from './signInLink.tsx';
import { UserApiTokensDialog } from './userApiTokens.tsx';
import { UserInvitationDialog, UserPasswordResetDialog } from './userDelivery.tsx';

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
