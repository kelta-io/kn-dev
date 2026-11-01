// The record actions a route row's `actions` may name (spec p1/11 → Page components; finding 19).
// A key that is not here is not shown.
import type { RecordAction } from '@kn/blocks';
import { SignInLinkDialog } from './signInLink.tsx';

export const RECORD_ACTIONS: Readonly<Record<string, RecordAction>> = {
  'core.users.sign-in-link': {
    key: 'core.users.sign-in-link',
    labelKey: 'core.signInLink.action',
    visible: ({ permissions }) => permissions.systemPermissions.MANAGE_USERS === true,
    Dialog: SignInLinkDialog,
  },
};
