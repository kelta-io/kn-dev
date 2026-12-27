// The value the shell provides and the one context every `@kn/shell-api` hook reads. Internal: the
// root (`index.ts`, the module surface) and `setup.tsx` (first-party members) both read it, so the
// shell, its first-party bundles and module bundles share this one context object through the
// import map (kn-dev spec p2/09a → Shared singletons, spec p4/08 C20).
//
// No token, refresh or session object is reachable from here: a bundle calls the API through
// `@kn/sdk`'s `useApi()` and the issuer only through `useIssuer()`'s explicit commands.
import type { ViewRegistry } from '@kn/blocks/view-runtime';
import type { PrincipalPermissions, UiMenuItems } from '@kn/sdk';
import type { Messages } from '@kn/ui';
import type { UseQueryResult } from '@tanstack/react-query';
import { type ComponentType, createContext, type ReactNode, useContext } from 'react';

export interface Workspace {
  readonly slug: string;
  readonly name: string;
}

/** One route row of the caller's table (spec p1/11 → `ui-routes`). */
export interface RouteRow {
  readonly id: string;
  readonly name: string;
  readonly path: string;
  readonly area: string | null;
  readonly chrome: string | null;
  readonly target: unknown;
  readonly title: string | null;
  readonly description: string | null;
  readonly icon: string | null;
  readonly permissions: readonly string[];
  readonly setupCategory: string | null;
  readonly enabled: boolean;
  readonly sortOrder: number;
}

export interface SetupCategory {
  readonly id: string;
  readonly name: string;
  readonly displayName: string;
  readonly description: string | null;
  readonly icon: string | null;
  readonly group: string;
  readonly sortOrder: number;
}

export type RouteParams = Readonly<Record<string, string | undefined>>;

export interface RouteTable {
  /** The caller's rows, by `sortOrder`, then `name`. */
  readonly rows: readonly RouteRow[];
  /** The setup categories the caller's rows name. */
  readonly setupCategories: readonly SetupCategory[];
  get(name: string): RouteRow | undefined;
  /** The current route's row, or undefined. */
  readonly current: RouteRow | undefined;
}

/** Navigation by route name: pages never spell a path (spec p1/11 → Router → Links). */
export interface Navigation {
  navigate(route: string, params?: RouteParams, options?: { readonly replace?: boolean }): void;
  href(route: string, params?: RouteParams): string;
  has(route: string): boolean;
}

/** A collection as the shell's collection lists read it. */
export interface CollectionSummary {
  readonly id: string;
  readonly name: string;
  /** The immutable wire-id prefix (p10/09 R7), when served by the collection API. */
  readonly idPrefix?: string;
  readonly displayName: string;
  readonly description: string | null;
  readonly active: boolean;
  readonly systemCollection: boolean;
}

/** `app`: active, non-system, by display name; `all`: every collection, by name. */
export type CollectionScope = 'app' | 'all';

/** The chrome regions a shared menu can drive (spec p2/22 → Regions). */
export type MenuRegion = 'app' | 'setup' | 'user' | 'bar';

/** Where a chrome is: an item's `areas` narrows it to these (`portal`: kn-dev spec p5/10). */
export type MenuArea = 'app' | 'setup' | 'portal';

/** One filtered tree of a region, with the layout it renders in. */
export interface MenuItemsProps {
  readonly items: UiMenuItems;
  readonly area: MenuArea;
  readonly layout: 'bar' | 'sidebar';
  /** Which groups start open (kn-dev spec p8/36 R12): every one, or the one holding the current page. */
  readonly openGroups?: 'all' | 'current' | undefined;
}

/**
 * The one frame of the app, the portal and setup (kn-dev spec p8/36 R1–R6, R11): a sidebar beside
 * the page, or below 1024 px a top bar whose menu button opens the same sidebar as a panel.
 */
export interface FrameProps {
  readonly area: MenuArea;
  /** The navigation landmark's name. */
  readonly label: string;
  /** What the top bar's search offers. */
  readonly items: UiMenuItems;
  /** The sidebar, top to bottom; `FrameMenu` is its one scrolling part. Absent: no sidebar. */
  readonly sidebar?: ReactNode;
  /** A strip above the page; empty, it draws nothing. */
  readonly header?: ReactNode;
  readonly testId?: string | undefined;
  /** The page: it holds the `main` landmark. */
  readonly children?: ReactNode;
}

/** An issuer answer: the status, the parsed JSON body (or undefined) and the request id. */
export interface IssuerAnswer {
  readonly status: number;
  readonly body: unknown;
  readonly requestId: string | null;
}

/** Explicit issuer commands exposed to setup; never a token, session or raw transport. */
export interface Issuer {
  /** `POST {issuerBase}/{slug}/claim-links` for the user (spec p1/11 finding 19). */
  mintClaimLink(userId: string): Promise<IssuerAnswer>;
  /** Queue an invitation; P2/17 returns an opaque pending receipt, never a URL. */
  inviteUser(userId: string): Promise<IssuerAnswer>;
  /** Explicit confirmed session-ending password reset. */
  resetUserPassword(userId: string): Promise<IssuerAnswer>;
  /** Ends a user's sign-in lockout (kn-dev spec p5/04 C10): `201` carries `wasLocked`. */
  unlockUser(userId: string): Promise<IssuerAnswer>;
  /** Mails the user a verification link (kn-dev spec p5/03): `202` with an opaque pending receipt. */
  requestEmailVerification(userId: string): Promise<IssuerAnswer>;
  /** An app's secrets, oldest first; never a secret's value (kn-dev spec p5/08 C7). */
  listConnectedAppSecrets(appId: string): Promise<IssuerAnswer>;
  /** Mints an app secret (spec p5/08 C6): `201` carries `secret` in this answer only. */
  mintConnectedAppSecret(appId: string, expiresAt: string | null): Promise<IssuerAnswer>;
  /** Deletes an app secret (spec p5/08 C7); `204`. */
  deleteConnectedAppSecret(secretId: string): Promise<IssuerAnswer>;
  /** One page of an app's grants, newest first (spec p5/08 C20); `after` is `links.next`'s cursor. */
  listConnectedAppGrants(
    appId: string,
    page: { readonly active: boolean; readonly after?: string | undefined },
  ): Promise<IssuerAnswer>;
  /** Revokes an app grant (spec p5/08 C21); `204`. */
  revokeConnectedAppGrant(grantId: string): Promise<IssuerAnswer>;
  /** A user's second factor, a list of 0 or 1 `mfa-factors` (kn-dev spec p5/05 C11); never a seed. */
  listMfaFactors(userId: string): Promise<IssuerAnswer>;
  /** Resets a user's second factor (kn-dev spec p5/05 C11): `204`, or `403 REAUTHENTICATION_REQUIRED`. */
  resetMfaFactor(factorId: string): Promise<IssuerAnswer>;
  /**
   * One page of a user's device sessions (kn-dev spec p8/03 R21, R50: `filter[user]`, with
   * `MANAGE_USERS`), newest use first; `after` is `links.next`'s cursor. Never a token.
   */
  listDeviceSessions(userId: string, after: string | undefined): Promise<IssuerAnswer>;
  /** Ends one device session (kn-dev spec p8/03 R22): `204`. */
  deleteDeviceSession(sessionId: string): Promise<IssuerAnswer>;
  /** Signs a user out everywhere (kn-dev spec p8/03 R23, R50): `201` with `grantsRevoked`. */
  signOutEverywhere(userId: string): Promise<IssuerAnswer>;
  /**
   * Signs the caller in again with `prompt=login` and comes back to the current page (kn-dev spec
   * p5/05 C13: the step-up a reset asks for). The page is left; nothing is returned.
   */
  reauthenticate(): void;
}

export interface ChromeSlotsProps {
  readonly slot: 'shell.header' | 'shell.overlay';
  readonly area: 'app' | 'setup';
}

/** The chrome parts a bundle's chrome reuses, so it looks like the shell's. */
/**
 * The registry the shell gives a view a first-party bundle mounts (kn-dev spec p4/08 C10, p2/46):
 * `children` gets it for its `CoreView`. A view of area `setup` under a setup route gets the setup
 * bundle's blocks. `base` is the registry the view starts from (default: the compiled table).
 */
export interface ViewBlocksProps {
  readonly area: string;
  readonly base?: ViewRegistry | undefined;
  readonly children: (registry: ViewRegistry) => ReactNode;
}

export interface ChromeParts {
  readonly Brand: ComponentType;
  readonly Main: ComponentType;
  readonly SkipLinks: ComponentType<{ readonly navigation: boolean }>;
  readonly UserMenu: ComponentType<{ readonly area: 'app' | 'setup' }>;
  readonly MenuItems: ComponentType<MenuItemsProps>;
  readonly Frame: ComponentType<FrameProps>;
  /** The menu of a frame's sidebar, in its navigation landmark. */
  readonly FrameMenu: ComponentType<Omit<MenuItemsProps, 'layout'>>;
  readonly CommandPalette: ComponentType<{ readonly items: UiMenuItems }>;
  readonly ChromeSlots: ComponentType<ChromeSlotsProps>;
  /**
   * The setup host (kn-dev spec p2/41 → The setup chrome): reads the copy catalog and the chrome
   * view `core.chrome.setup`, mounts it around the router's page, falls back to a compiled frame.
   */
  readonly SetupHost: ComponentType;
  /** The router's page in the `main` landmark, then `shell.overlay` rows: the `kn.outlet` block. */
  readonly SetupOutlet: ComponentType;
  /** The shell's module loader for a view a first-party bundle mounts (the view builder's preview). */
  readonly ViewBlocks: ComponentType<ViewBlocksProps>;
}

/** The value the shell provides. Hook members are called as hooks (the same order every render). */
export interface ShellApi {
  readonly workspace: Workspace;
  readonly permissions: PrincipalPermissions;
  readonly routes: Omit<RouteTable, 'current'>;
  readonly useCurrentRoute: () => RouteRow | undefined;
  /** A region's items for the area, or its last resort. Never empty for `user`. */
  readonly useRegionItems: (region: MenuRegion, area: MenuArea) => UiMenuItems;
  /** Asks the frame for the whole width while the calling page is mounted (kn-dev spec p8/36 R13). */
  readonly useFullPage: () => void;
  readonly useNavigation: () => Navigation;
  readonly useCollections: (scope: CollectionScope) => UseQueryResult<CollectionSummary[]>;
  readonly issuer: Issuer;
  /** Adds messages to the shell's catalog; a key already there keeps its message. */
  readonly addMessages: (messages: Messages) => void;
  /** The browser's `localStorage` (a fake in tests). */
  readonly localStorage: Storage;
  readonly parts: ChromeParts;
}

export const ShellApiContext = createContext<ShellApi | null>(null);

export function useShellApi(hook: string): ShellApi {
  const value = useContext(ShellApiContext);
  if (value === null) {
    throw new Error(`${hook}: no ShellApiProvider above this component`);
  }
  return value;
}
