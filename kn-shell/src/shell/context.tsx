// What every signed-in page reads from the shell (spec p1/11 → Boot step 7, Ready): the
// workspace, the caller, the route table, the issuer client and the page-level moves.
import type { ModuleRouteRef } from '@kn/blocks';
import type { PrincipalPermissions } from '@kn/sdk';
import type { Messages } from '@kn/ui';
import { createContext, type ReactNode, useContext } from 'react';
import type { IssuerClient } from '../auth/issuerClient.ts';
import type { PageNavigation } from '../auth/navigation.ts';
import type { ModuleLoader } from '../boot/bundles.ts';
import type { ShellConfig } from '../boot/config.ts';
import type { BridgeDeps } from '../boot/isolated/bridge.ts';
import type { IsolatedRefs } from '../boot/isolated/refs.ts';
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
  /** Loads the current page in safe mode (boot posts the entry first). */
  readonly enterSafeMode: () => void;
  /** Leaves safe mode for this tab and loads the current page normally. */
  readonly exitSafeMode: () => void;
  readonly now: () => number;
  readonly signOut: () => void;
  /** A step-up: signs in again with `prompt=login` and comes back to this page (kn-dev spec p5/05 C13). */
  readonly reauthenticate: () => void;
  /**
   * The module bundles of the tenant's manifest (kn-dev spec p4/08 C9, C10): the loader, a manifest
   * re-read and a page reload for a node's Retry. Absent: no module code resolves (tests, safe mode).
   */
  readonly modules?: ModuleHost;
}

/** What a view needs to resolve a module key (kn-dev spec p4/08 C10). */
export interface ModuleHost {
  readonly loader: ModuleLoader;
  /** Re-reads the manifest; settles once its refs are applied. */
  readonly recheck: () => Promise<void>;
  /** A full reload: only a person's Retry calls it, with the same ref. */
  readonly reload: () => void;
  /**
   * The manifest's isolated refs (kn-dev spec p4/14 C10): a key one of them exposes renders in a
   * sandboxed frame. Absent: no isolated key resolves.
   */
  readonly isolated?: IsolatedRefs;
  /** The bridge's ports (tests); default the browser's. */
  readonly bridgeDeps?: BridgeDeps;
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
