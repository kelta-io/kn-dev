// The users' record action `core.users.sign-in-link` (spec p1/11 → Page components; finding 19),
// exposed by the setup bundle (spec p2/09a). It carries the bundle's messages: the shell registers
// them when it loads the action, before the record page shows its label.
import type { RecordAction } from '@kn/shell-api';
import type { Messages } from '@kn/ui';
import { SETUP_MESSAGES } from '../messages.ts';
import { SignInLinkDialog } from './signInLink.tsx';

export const signInLinkAction: RecordAction & { readonly messages: Messages } = {
  key: 'core.users.sign-in-link',
  labelKey: 'core.signInLink.action',
  visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
  Dialog: SignInLinkDialog,
  messages: SETUP_MESSAGES,
};
