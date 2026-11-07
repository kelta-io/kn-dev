// The shell's side of `@kn/shell-api` (spec p2/09a): the value a bundle reaches the shell
// through, built from the `ShellValue` and the router's hooks. No token, refresh or session object
// is in it; only the explicit setup issuer commands are exposed.
import { type ShellApi, ShellApiProvider } from '@kn/shell-api';
import { type ReactNode, useMemo } from 'react';
import { MenuItems, useRegionItems } from '../chrome/MenuItems.tsx';
import { Brand, Main, SkipLinks } from '../chrome/parts.tsx';
import { UserMenu } from '../chrome/UserMenu.tsx';
import { CommandPalette } from '../palette/CommandPalette.tsx';
import { useCurrentRow, useShellNavigation } from '../router/navigation.ts';
import { ChromeSlots } from '../slots/slots.tsx';
import { useCollections } from './collections.ts';
import { type ShellValue, useShell } from './context.tsx';

const PARTS: ShellApi['parts'] = { Brand, Main, SkipLinks, UserMenu, MenuItems, CommandPalette, ChromeSlots };

export function createShellApi(shell: ShellValue): ShellApi {
  const { issuer } = shell;
  return {
    workspace: shell.workspace,
    permissions: shell.permissions,
    routes: { rows: shell.routes.rows, setupCategories: shell.setupCategories, get: shell.routes.get },
    useCurrentRoute: useCurrentRow,
    useRegionItems,
    useNavigation: useShellNavigation,
    useCollections,
    issuer: {
      mintClaimLink: (userId) => issuer.mintClaimLink(userId),
      inviteUser: (userId) => issuer.inviteUser(userId),
      resetUserPassword: (userId) => issuer.resetUserPassword(userId),
    },
    addMessages: shell.addMessages,
    localStorage: shell.localStorage,
    parts: PARTS,
  };
}

/** Provides `@kn/shell-api` below the `ShellProvider`. */
export function ShellApiBridge({ children }: { readonly children: ReactNode }): ReactNode {
  const shell = useShell();
  const value = useMemo(() => createShellApi(shell), [shell]);
  return <ShellApiProvider value={value}>{children}</ShellApiProvider>;
}
