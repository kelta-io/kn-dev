// @kn/shell-api: the first-party shell API a bundle of the shell uses (the workspace, permissions,
// the route table, navigation, collections). It is not a module contract: module code UI is
// retired (kn-dev spec p4/16 C16), so nothing here registers code. The first-party members (the
// provider, the issuer, copy, storage, the chrome parts) are `@kn/shell-api/setup`.

import type { PrincipalPermissions } from '@kn/sdk';
import type { UseQueryResult } from '@tanstack/react-query';
import type { CollectionScope, CollectionSummary, Navigation, RouteRow, RouteTable, Workspace } from './api.ts';
import { useShellApi } from './api.ts';

export type {
  CollectionScope,
  CollectionSummary,
  Navigation,
  RouteParams,
  RouteRow,
  RouteTable,
  SetupCategory,
  Workspace,
} from './api.ts';

export function useWorkspace(): Workspace {
  return useShellApi('useWorkspace').workspace;
}

/** The caller's permissions, as boot loaded them. */
export function usePermissions(): PrincipalPermissions {
  return useShellApi('usePermissions').permissions;
}

export function useRouteTable(): RouteTable {
  const api = useShellApi('useRouteTable');
  const current = api.useCurrentRoute();
  const { rows, setupCategories, get } = api.routes;
  return { rows, setupCategories, get, current };
}

export function useNavigation(): Navigation {
  return useShellApi('useNavigation').useNavigation();
}

export function useCollections(scope: CollectionScope): UseQueryResult<CollectionSummary[]> {
  return useShellApi('useCollections').useCollections(scope);
}

/** Any-of (spec p1/11 → Router → Permission): no list, or one permission of it held as `true`. */
export function mayOpen(row: Pick<RouteRow, 'permissions'>, held: Readonly<Record<string, boolean>>): boolean {
  return row.permissions.length === 0 || row.permissions.some((name) => held[name] === true);
}

export function byOrderThenName<T extends { readonly sortOrder: number; readonly name: string }>(a: T, b: T): number {
  return a.sortOrder - b.sortOrder || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
}
