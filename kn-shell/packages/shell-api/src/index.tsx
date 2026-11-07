// @kn/shell-api (kn-dev spec p2/09a → `@kn/shell-api`): the narrow surface a UI bundle reaches the
// shell through, and the only shell import a bundle may make. The shell builds a `ShellApi` value
// and provides it above its router; a bundle reads it with the hooks below. It is a shared
// singleton (the import map), so the shell and every bundle get this one context object.
//
// No token, refresh or session object is reachable from here: a bundle calls the API through
// `@kn/sdk`'s `useApi()` and the issuer only through `useIssuer().mintClaimLink`.
import type { PrincipalPermissions, UiMenuItems } from '@kn/sdk';
import type { Messages } from '@kn/ui';
import type { UseQueryResult } from '@tanstack/react-query';
import { type ComponentType, createContext, type ReactNode, useContext } from 'react';

export type { RecordAction, RecordActionProps } from '@kn/blocks';

/** A page component's props: the route row's `params`, bindings resolved. */
export type PageProps = Readonly<Record<string, unknown>>;

/** A chrome's props: none; it renders the page through `Main`. */
export type ChromeProps = Readonly<Record<string, never>>;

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

/** The chrome regions a shared menu can drive (spec p2/22 → Regions). */
export type MenuRegion = 'app' | 'setup' | 'user';

/** Where a chrome is: an item's `areas` narrows it to these. */
export type MenuArea = 'app' | 'setup';

/** One filtered tree of a region, with the layout it renders in. */
export interface MenuItemsProps {
  readonly items: UiMenuItems;
  readonly area: MenuArea;
  readonly layout: 'bar' | 'sidebar';
}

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
}

/** A collection as the shell's collection lists read it. */
export interface CollectionSummary {
  readonly id: string;
  readonly name: string;
  readonly displayName: string;
  readonly description: string | null;
  readonly active: boolean;
  readonly systemCollection: boolean;
}

/** `app`: active, non-system, by display name; `all`: every collection, by name. */
export type CollectionScope = 'app' | 'all';

export interface ChromeSlotsProps {
  readonly slot: 'shell.header' | 'shell.overlay';
  readonly area: 'app' | 'setup';
}

/** The chrome parts a bundle's chrome reuses, so it looks like the shell's. */
export interface ChromeParts {
  readonly Brand: ComponentType;
  readonly Main: ComponentType;
  readonly SkipLinks: ComponentType<{ readonly navigation: boolean }>;
  readonly UserMenu: ComponentType<{ readonly area: 'app' | 'setup' }>;
  readonly MenuItems: ComponentType<MenuItemsProps>;
  readonly CommandPalette: ComponentType<{ readonly items: UiMenuItems }>;
  readonly ChromeSlots: ComponentType<ChromeSlotsProps>;
  /**
   * The setup host (kn-dev spec p2/41 → The setup chrome): reads the copy catalog and the chrome
   * view `core.chrome.setup`, mounts it around the router's page, falls back to a compiled frame.
   */
  readonly SetupHost: ComponentType;
  /** The router's page in the `main` landmark, then `shell.overlay` rows: the `kn.outlet` block. */
  readonly SetupOutlet: ComponentType;
}

/** The value the shell provides. Hook members are called as hooks (the same order every render). */
export interface ShellApi {
  readonly workspace: Workspace;
  readonly permissions: PrincipalPermissions;
  readonly routes: Omit<RouteTable, 'current'>;
  readonly useCurrentRoute: () => RouteRow | undefined;
  /** A region's items for the area, or its last resort. Never empty for `user`. */
  readonly useRegionItems: (region: MenuRegion, area: MenuArea) => UiMenuItems;
  readonly useNavigation: () => Navigation;
  readonly useCollections: (scope: CollectionScope) => UseQueryResult<CollectionSummary[]>;
  readonly issuer: Issuer;
  /** Adds messages to the shell's catalog; a key already there keeps its message. */
  readonly addMessages: (messages: Messages) => void;
  /** The browser's `localStorage` (a fake in tests). */
  readonly localStorage: Storage;
  readonly parts: ChromeParts;
}

const ShellApiContext = createContext<ShellApi | null>(null);

export function ShellApiProvider({
  value,
  children,
}: {
  readonly value: ShellApi;
  readonly children: ReactNode;
}): ReactNode {
  return <ShellApiContext.Provider value={value}>{children}</ShellApiContext.Provider>;
}

function useShellApi(hook: string): ShellApi {
  const value = useContext(ShellApiContext);
  if (value === null) {
    throw new Error(`${hook}: no ShellApiProvider above this component`);
  }
  return value;
}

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

export function useIssuer(): Issuer {
  return useShellApi('useIssuer').issuer;
}

/** Registers a bundle's messages with the shell's catalog (idempotent; call it at the top of a page). */
export function useMessages(messages: Messages): void {
  useShellApi('useMessages').addMessages(messages);
}

export function useLocalStorage(): Storage {
  return useShellApi('useLocalStorage').localStorage;
}

export function useCollections(scope: CollectionScope): UseQueryResult<CollectionSummary[]> {
  return useShellApi('useCollections').useCollections(scope);
}

/** The product mark and the workspace name. */
export function Brand(): ReactNode {
  const { Brand: Part } = useShellApi('Brand').parts;
  return <Part />;
}

/** The page's `main` landmark, rendering the route's page. */
export function Main(): ReactNode {
  const { Main: Part } = useShellApi('Main').parts;
  return <Part />;
}

export function SkipLinks({ navigation }: { readonly navigation: boolean }): ReactNode {
  const { SkipLinks: Part } = useShellApi('SkipLinks').parts;
  return <Part navigation={navigation} />;
}

export function UserMenu({ area }: { readonly area: 'app' | 'setup' }): ReactNode {
  const { UserMenu: Part } = useShellApi('UserMenu').parts;
  return <Part area={area} />;
}

/** The one renderer of a menu's items (spec p2/22 → One renderer). */
export function MenuItems(props: MenuItemsProps): ReactNode {
  const { MenuItems: Part } = useShellApi('MenuItems').parts;
  return <Part {...props} />;
}

/** The search button and the palette (spec p2/22 → Command palette). */
export function CommandPalette({ items }: { readonly items: UiMenuItems }): ReactNode {
  const { CommandPalette: Part } = useShellApi('CommandPalette').parts;
  return <Part items={items} />;
}

/** A chrome's slot assignments of its area (kn-dev spec p2/34 R22). */
export function ChromeSlots(props: ChromeSlotsProps): ReactNode {
  const { ChromeSlots: Part } = useShellApi('ChromeSlots').parts;
  return <Part {...props} />;
}

/** A setup chrome's host: the chrome view around the page, or the fallback frame. */
export function SetupHost(): ReactNode {
  const { SetupHost: Part } = useShellApi('SetupHost').parts;
  return <Part />;
}

/** The setup chrome's outlet: where the router's page renders. */
export function SetupOutlet(): ReactNode {
  const { SetupOutlet: Part } = useShellApi('SetupOutlet').parts;
  return <Part />;
}

export function useRegionItems(region: MenuRegion, area: MenuArea): UiMenuItems {
  return useShellApi('useRegionItems').useRegionItems(region, area);
}

/** Any-of (spec p1/11 → Router → Permission): no list, or one permission of it held as `true`. */
export function mayOpen(row: Pick<RouteRow, 'permissions'>, held: Readonly<Record<string, boolean>>): boolean {
  return row.permissions.length === 0 || row.permissions.some((name) => held[name] === true);
}

export function byOrderThenName<T extends { readonly sortOrder: number; readonly name: string }>(a: T, b: T): number {
  return a.sortOrder - b.sortOrder || (a.name < b.name ? -1 : a.name > b.name ? 1 : 0);
}
