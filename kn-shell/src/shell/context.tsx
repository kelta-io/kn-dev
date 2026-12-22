// What every signed-in page reads from the shell (spec p1/11 → Boot step 7, Ready): the
// workspace, the caller, the route table, the issuer client and the page-level moves.
import type { ModuleRouteRef } from '@kn/blocks';
import type { PrincipalPermissions } from '@kn/sdk';
import type { Messages } from '@kn/ui';
import { createContext, type ReactNode, useContext } from 'react';
import type { StartOutcome } from '../auth/impersonation.ts';
import type { ImpersonationRequest, IssuerClient } from '../auth/issuerClient.ts';
import type { PageNavigation } from '../auth/navigation.ts';
import type { SwitchOutcome } from '../auth/switch.ts';
import type { ShellConfig } from '../boot/config.ts';
import type { ManagedByGit, Principal, UiMenuRow, UiSetupCategoryRow, UiSlotRow } from '../boot/loads.ts';
import type { Workspace } from '../boot/machine.ts';
import type { ApiFactory } from '../boot/ports.ts';
import type { RouteTable } from '../router/table.ts';

export interface ShellValue {
  readonly config: ShellConfig;
  readonly workspace: Workspace;
  /** The caller (`GET /api/me`, spec p2/40). */
  readonly principal: Principal;
  /** The caller's email for display: `/api/me`'s, else the ID token's claim. */
  readonly email: string | null;
  readonly permissions: PrincipalPermissions;
  /** Effective `client` settings by key (`GET /api/me/settings`); the blocks read `ui.map.*` (spec p2/05). */
  readonly settings: Readonly<Record<string, unknown>>;
  readonly routes: RouteTable;
  readonly setupCategories: readonly UiSetupCategoryRow[];
  /** The caller's shared menus (spec p2/22). */
  readonly menus: readonly UiMenuRow[];
  /** The caller's personal menu as boot read it, or null. */
  readonly favorites: UiMenuRow | null;
  /** The slot assignments that apply to the caller (spec p2/34). */
  readonly slotAssignments: readonly UiSlotRow[];
  readonly issuer: IssuerClient;
  /** Anonymous clients for the workspace switcher's slug check. */
  readonly apiFor: ApiFactory;
  readonly localStorage: Storage;
  /** Full page loads (another workspace, the chooser). */
  readonly navigation: PageNavigation;
  /** Adds a bundle's messages to the app's catalog (spec p2/09a; a key already there stays). */
  readonly addMessages: (messages: Messages) => void;
  /** Writes the data catalog over the app's (kn-dev spec p2/41 → Copy): its keys win. */
  readonly replaceMessages: (messages: Messages) => void;
  /** A view's `$message` resolver over the app's catalog; undefined for a missing key. */
  readonly messageText: (key: string, values: Readonly<Record<string, unknown>>) => string | undefined;
  /** The manifest's hash of the caller's catalog: a move means the catalog changed. */
  readonly messagesVersion: string | null;
  /** This tab is in safe mode (kn-dev spec p2/41 → Safe mode): every re-read goes to the safe routes. */
  readonly safeMode: boolean;
  /** The manifest says the caller may enter safe mode. */
  readonly safeModeAvailable: boolean;
  /** The tenant's `config.managed-by-git` (kn-dev spec p2/37 R18). */
  readonly managedByGit: ManagedByGit;
  /** The route the caller lands on after sign-in (the manifest's `home`, kn-dev spec p5/10), or null. */
  readonly home: string | null;
  /** The module routes the caller may call (the manifest's `moduleRoutes`, kn-dev spec p4/12 C34). */
  readonly moduleRoutes: readonly ModuleRouteRef[];
  /** The `GET /api/ui/manifest` document as read: the shared core installs it (kn-dev spec p2/46 R36). */
  readonly manifestDocument?: unknown;
  /** The app's message catalog as it stands (the shared core resolves `$message` from it, kn-dev spec p2/46 R36). */
  readonly messages?: Readonly<Record<string, unknown>>;
  /** Tells `listener` after the catalog changes; returns the unsubscribe. */
  readonly messagesChanged?: (listener: () => void) => () => void;
  /** Loads the current page in safe mode (boot posts the entry first). */
  readonly enterSafeMode: () => void;
  /** Leaves safe mode for this tab and loads the current page normally. */
  readonly exitSafeMode: () => void;
  readonly now: () => number;
  readonly signOut: () => void;
  /** A step-up: signs in again with `prompt=login` and comes back to this page (kn-dev spec p5/05 C13). */
  readonly reauthenticate: () => void;
  /**
   * Moves this sign-in to another of the caller's assignments (kn-dev spec p9/02 C16): a switch
   * reboots the page; a step-up leaves for the issuer's picker. `invalid-target` and `failed`
   * changed nothing.
   */
  readonly switchAssignment: (assignmentId: string) => Promise<SwitchOutcome>;
  /**
   * Opens an impersonation of a user with the person's own token and, on `started`, holds its token
   * in this tab's memory and boots the shell again as the target (kn-dev spec p10/14 R39, R50).
   */
  readonly startImpersonation: (request: ImpersonationRequest, targetName: string) => Promise<StartOutcome>;
  /** Ends the impersonation this tab holds and boots again as the person (R44). */
  readonly endImpersonation: () => Promise<boolean>;
  /**
   * Reads `/api/me` again and replaces the principal and its permissions (kn-dev spec p8/27 R25):
   * the views' zone, locale and week start follow without a reload.
   */
  readonly refreshMe: () => Promise<void>;
}

const ShellContext = createContext<ShellValue | null>(null);

export function ShellProvider({
  value,
  children,
}: {
  readonly value: ShellValue;
  readonly children: ReactNode;
}): ReactNode {
  return <ShellContext.Provider value={value}>{children}</ShellContext.Provider>;
}

export function useShell(): ShellValue {
  const value = useContext(ShellContext);
  if (value === null) {
    throw new Error('useShell: no ShellProvider above this component');
  }
  return value;
}

/** A system permission is held only when its value is `true` (spec p1/06 R27). */
export function holds(permissions: PrincipalPermissions, name: string): boolean {
  return permissions.systemPermissions[name] === true;
}
