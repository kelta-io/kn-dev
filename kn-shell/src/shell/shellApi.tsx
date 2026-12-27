// The shell's side of `@kn/shell-api` (spec p2/09a): the value a bundle reaches the shell
// through, built from the `ShellValue` and the router's hooks. No token, refresh or session object
// is in it; only the explicit setup issuer commands are exposed.
import { type ShellApi, ShellApiProvider, type ViewBlocksProps } from '@kn/shell-api/setup';
import { lazy, type ReactNode, Suspense, useMemo } from 'react';
import { lazyWithReload } from '../boot/chunk.ts';
import { Frame, FrameMenu, useFullPage } from '../chrome/Frame.tsx';
import { MenuItems, useRegionItems } from '../chrome/MenuItems.tsx';
import { BareChromeFrame, Brand, Main, SkipLinks } from '../chrome/parts.tsx';
import { ChromeOutlet } from '../chrome/setupOutlet.tsx';
import { UserMenu } from '../chrome/UserMenu.tsx';
import { Loading } from '../pages/status.tsx';
import { CommandPalette } from '../palette/CommandPalette.tsx';
import { useCurrentRow, useShellNavigation } from '../router/navigation.ts';
import { ChromeSlots } from '../slots/slots.tsx';
import { useCollections } from './collections.ts';
import { type ShellValue, useShell } from './context.tsx';

// The host reads views, so it is a lazy chunk with the view runtime: a member's entry never holds it.
const LazySetupHost = lazy(
  lazyWithReload(async () => ({ default: (await import('../pages/SetupHost.tsx')).SetupHost })),
);

function SetupHost(): ReactNode {
  return (
    <Suspense
      fallback={
        <BareChromeFrame>
          <Loading />
        </BareChromeFrame>
      }
    >
      <LazySetupHost />
    </Suspense>
  );
}

// A first-party bundle's view with its module keys resolved (kn-dev spec p4/08 C10: the view
// builder's preview): a lazy chunk with the view runtime, as the host is.
const LazyViewBlocks = lazy(
  lazyWithReload(async () => ({ default: (await import('../pages/ViewPage.tsx')).DraftViewBlocks })),
);

function ViewBlocks(props: ViewBlocksProps): ReactNode {
  return (
    <Suspense fallback={<Loading />}>
      <LazyViewBlocks {...props} />
    </Suspense>
  );
}

const PARTS: ShellApi['parts'] = {
  Brand,
  Main,
  SkipLinks,
  UserMenu,
  MenuItems,
  Frame,
  FrameMenu,
  CommandPalette,
  ChromeSlots,
  SetupHost,
  SetupOutlet: ChromeOutlet,
  ViewBlocks,
};

export function createShellApi(shell: ShellValue): ShellApi {
  const { issuer } = shell;
  return {
    workspace: shell.workspace,
    permissions: shell.permissions,
    routes: { rows: shell.routes.rows, setupCategories: shell.setupCategories, get: shell.routes.get },
    useCurrentRoute: useCurrentRow,
    useRegionItems,
    useFullPage,
    useNavigation: useShellNavigation,
    useCollections,
    issuer: {
      mintClaimLink: (userId) => issuer.mintClaimLink(userId),
      inviteUser: (userId) => issuer.inviteUser(userId),
      resetUserPassword: (userId) => issuer.resetUserPassword(userId),
      unlockUser: (userId) => issuer.unlockUser(userId),
      requestEmailVerification: (userId) => issuer.requestEmailVerification(userId),
      listConnectedAppSecrets: (appId) => issuer.listConnectedAppSecrets(appId),
      mintConnectedAppSecret: (appId, expiresAt) => issuer.mintConnectedAppSecret(appId, expiresAt),
      deleteConnectedAppSecret: (secretId) => issuer.deleteConnectedAppSecret(secretId),
      listConnectedAppGrants: (appId, page) => issuer.listConnectedAppGrants(appId, page),
      revokeConnectedAppGrant: (grantId) => issuer.revokeConnectedAppGrant(grantId),
      listMfaFactors: (userId) => issuer.listMfaFactors(userId),
      resetMfaFactor: (factorId) => issuer.resetMfaFactor(factorId),
      listDeviceSessions: (userId, after) => issuer.listDeviceSessions(userId, after),
      deleteDeviceSession: (sessionId) => issuer.deleteDeviceSession(sessionId),
      // An admin's sign-out of a user: the caller's own current grant is not that user's to keep.
      signOutEverywhere: (userId) => issuer.signOutEverywhere(userId, false),
      reauthenticate: () => shell.reauthenticate(),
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
