// What every signed-in page reads from the shell (spec p1/11 → Boot step 7, Ready): the
// workspace, the caller, the route table, the issuer client and the page-level moves.
import type { PrincipalPermissions } from '@kn/sdk';
import type { Messages } from '@kn/ui';
import { createContext, type ReactNode, useContext } from 'react';
import type { IssuerClient } from '../auth/issuerClient.ts';
import type { PageNavigation } from '../auth/navigation.ts';
import type { ShellConfig } from '../boot/config.ts';
import type { Principal, UiMenuRow, UiSetupCategoryRow, UiSlotRow } from '../boot/loads.ts';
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
  readonly now: () => number;
  readonly signOut: () => void;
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
