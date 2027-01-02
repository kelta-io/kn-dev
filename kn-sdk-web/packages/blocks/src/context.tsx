import type { JsonApiResource, PrincipalPermissions } from '@kn/sdk';
import { type Density, Icon, useT, VisuallyHidden } from '@kn/ui';
import {
  type ComponentPropsWithRef,
  type ComponentType,
  createContext,
  type MouseEvent,
  type ReactNode,
  useContext,
  useEffect,
  useMemo,
} from 'react';
import type { Files } from './files.ts';
import type { ModuleRouteRef } from './module-route-button/redirect.ts';

export type RouteParams = Readonly<Record<string, string>>;

/** How a block reaches other pages. The shell implements it over its router (spec p1/11 → Router). */
export interface BlocksNavigation {
  /** href of a route by name; path params filled by name, extra params ignored. */
  href(route: string, params?: RouteParams): string;
  /**
   * Goes to a route. `query` replaces the page's query string: a list writes its state there
   * (spec p2/28 → URL state) with `replace` on its own route (`current()`).
   */
  navigate(
    route: string,
    params?: RouteParams,
    options?: { readonly replace?: boolean; readonly query?: Readonly<Record<string, string>> | undefined },
  ): void;
  /**
   * The route of one record of any collection, for reference links. Without it (or when it
   * answers null) a reference shows its display value as plain text.
   */
  recordRoute?(collection: string, id: string): { readonly route: string; readonly params: RouteParams } | null;
  /** The page the shell is on, for `kn.favorite-toggle`. Without it the toggle renders nothing. */
  current?(): { readonly route: string; readonly params: RouteParams } | null;
  /** A query parameter of the page the shell is on (spec p2/30 R20). */
  query?(name: string): string | null;
  /**
   * Leaves for an outside page (kn-dev spec ops/ui-portability R23): an `external` route target, a
   * `kn.module-route-button` redirect answer (spec p4/12 C20), the shell's links out. The caller
   * has already checked the URL. The web host opens a tab with `noopener` or assigns the location;
   * a native host opens the system browser. Required: no block falls back to `window.location`.
   */
  openExternal(target: ExternalTarget): void;
  /**
   * Kn-dev spec p8/10 R18: every route opens outside this page (the MCP view app opens the
   * workspace in the person's browser). A `RouteLink` then shows an "Open in Kelta" icon and name,
   * and every click goes to `navigate`, never to its `href`.
   */
  readonly opensOutside?: boolean;
}

/** An outside page to open (`BlocksNavigation.openExternal`). */
export interface ExternalTarget {
  /** An absolute URL its caller has checked. */
  readonly url: string;
  /** A new tab or window; otherwise the page leaves for it. */
  readonly newTab: boolean;
  /** Leaving replaces the current history entry (a route that only redirects out). */
  readonly replace?: boolean | undefined;
}

export interface RecordActionProps {
  readonly collection: string;
  readonly record: JsonApiResource;
  close(): void;
}

/** A record action of the detail's "More actions" menu (spec p1/11, finding 19). */
export interface RecordAction {
  /** Registry key, e.g. `core.users.sign-in-link`. */
  readonly key: string;
  /** Message key of the menu item. */
  readonly labelKey: string;
  visible?(context: {
    readonly collection: string;
    readonly record: JsonApiResource;
    readonly permissions: PrincipalPermissions;
  }): boolean;
  /** Opened when the menu item is chosen. */
  readonly Dialog: ComponentType<RecordActionProps>;
}

export interface BlocksFallbacks {
  /** The access-denied page, in place (403 FORBIDDEN). */
  readonly Forbidden: ComponentType;
  readonly NotFound: ComponentType<{ readonly what: 'record' | 'collection' }>;
}

/**
 * The sibling routes of a record block, filled with the `collection` and `id` parameters. `new`
 * and `edit` are optional: a collection whose pages have no create or edit route (the seeded
 * `users` pages edit inline only) gets no New or Edit control.
 */
export interface RouteNames {
  readonly list: string;
  readonly detail: string;
  readonly new?: string | undefined;
  readonly edit?: string | undefined;
}

/**
 * The shell's realtime subscriptions (spec p2/02 S1): a block holds its collection while it shows,
 * and the shell refetches the collection's queries on each event. The returned function releases
 * the hold. Reference-counted by the shell, so a page and a block may hold one collection twice.
 */
export interface BlocksRealtime {
  hold(collection: string): () => void;
}

/**
 * The host's density (kn-dev spec ops/ui-ledger R25): the user's `ui.density` and the choice of
 * another, which the host applies at once and writes as the user's own setting. A list offers it
 * beside its columns; without it the list has no density control.
 */
export interface BlocksDensity {
  readonly value: Density;
  readonly choose: (density: Density) => void;
}

/** The tab's own storage for work not saved yet, per workspace; the host clears it at sign-out. */
export type DraftStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>;

/** What a block that edits a whole page needs of its host (kn-dev spec p11/04 R4). */
export interface BlocksEditing {
  /** `null` where the host keeps nothing. */
  readonly drafts: DraftStorage | null;
  /** The zone the person's dates are read in; the server's own rule when absent. */
  readonly timeZone?: string | undefined;
  /** Asks before the page is left, reloaded or closed while `when` answers yes. Draws only the question. */
  readonly Leaving: ComponentType<LeavingProps>;
}

/** The one question before unsaved work is left behind (kn-dev spec p8/45 R5). */
export interface LeavingProps {
  readonly when: () => boolean;
  /** What is lost; the page's changes by default. */
  readonly description?: string | undefined;
  /** A step inside the page waits for the same answer. */
  readonly asked?: boolean | undefined;
  /** The answer, before the page is left: whether the work is discarded. */
  readonly onAnswer?: ((discard: boolean) => void) | undefined;
}

export interface BlocksContextValue {
  /** Kept drafts and the question before leaving them, when the host offers them. */
  readonly editing?: BlocksEditing | undefined;
  /** The host's density, when it offers one (ui-ledger R25). */
  readonly density?: BlocksDensity | undefined;
  readonly navigation: BlocksNavigation;
  readonly permissions: PrincipalPermissions;
  readonly recordActions: Readonly<Record<string, RecordAction>>;
  readonly fallbacks: BlocksFallbacks;
  readonly settings: ClientSettings;
  /** The signed-in user's id; null for none (a guest, an anonymous page). */
  readonly userId: string | null;
  /** The caller's binding node (`/api/me`'s `orgNode`, kn-dev spec p9/13 R5); null for none. */
  readonly orgNodeId: string | null;
  /** Null outside a realtime host: blocks then hold nothing and refetch only on their own. */
  readonly realtime: BlocksRealtime | null;
  /** The UI manifest's `moduleRoutes`: the module routes this user may call (spec p4/12 C34). */
  readonly moduleRoutes: readonly ModuleRouteRef[];
  /** The host's `Files` port: pick, save and, where offered, capture and share (ops/ui-portability R33). */
  readonly files: Files;
}

/** Effective `client` settings by key, as `GET /api/me/settings` serves them (spec p1/04). */
export type ClientSettings = Readonly<Record<string, unknown>>;

const BlocksContext = createContext<BlocksContextValue | null>(null);

export interface BlocksProviderProps {
  readonly navigation: BlocksNavigation;
  /** `GET /api/me/permissions` (`objectPermissions` may be `{}`). */
  readonly permissions: PrincipalPermissions;
  readonly recordActions?: Readonly<Record<string, RecordAction>>;
  readonly fallbacks: BlocksFallbacks;
  /**
   * `GET /api/me/settings` by key (the shell's boot load). The blocks read `ui.map.*` from it
   * (spec p2/05 → Map settings); without it no map shows.
   */
  readonly settings?: ClientSettings | undefined;
  /**
   * The signed-in user's id (`GET /api/me/permissions`' resource id). A list's `{"$user": "id"}`
   * filter value takes it; without it such a list stays empty and reads nothing (kn-dev spec p3/12).
   */
  readonly userId?: string | null | undefined;
  /**
   * The caller's binding node (`GET /api/me`'s `orgNode` relationship, kn-dev spec p9/13 R5). A
   * filter's `{"$user": "orgNode"}` takes it; without it such a read returns nothing.
   */
  readonly orgNodeId?: string | null | undefined;
  /** The shell's realtime registry: a `kn.record-list` holds its collection wherever it renders. */
  readonly realtime?: BlocksRealtime | null | undefined;
  /**
   * The UI manifest's `moduleRoutes` (`GET /api/ui/manifest`, kn-dev spec p4/12 C34). A
   * `kn.module-route-button` shows only for a route listed here; without it none shows.
   */
  readonly moduleRoutes?: readonly ModuleRouteRef[] | undefined;
  /**
   * The host's files (kn-dev spec ops/ui-portability R33): the web host passes `webFiles`. A block
   * never reaches a file picker, a download or a share sheet any other way.
   */
  readonly files: Files;
  /** The host's density (kn-dev spec ops/ui-ledger R25); without it no list offers one. */
  readonly density?: BlocksDensity | undefined;
  /** Kept drafts and the question before leaving them (kn-dev spec p11/04 R4). */
  readonly editing?: BlocksEditing | undefined;
  readonly children: ReactNode;
}

const NO_ACTIONS: Readonly<Record<string, RecordAction>> = {};
const NO_SETTINGS: ClientSettings = {};
const NO_MODULE_ROUTES: readonly ModuleRouteRef[] = [];

/** What every block needs from the shell. Render it inside `ApiProvider`, `QueryClientProvider` and `I18nProvider`. */
export function BlocksProvider({
  navigation,
  permissions,
  recordActions = NO_ACTIONS,
  fallbacks,
  settings = NO_SETTINGS,
  userId = null,
  orgNodeId = null,
  realtime = null,
  moduleRoutes = NO_MODULE_ROUTES,
  files,
  density,
  editing,
  children,
}: BlocksProviderProps): ReactNode {
  const value = useMemo(
    () => ({
      navigation,
      permissions,
      recordActions,
      fallbacks,
      settings,
      userId,
      orgNodeId,
      realtime,
      moduleRoutes,
      files,
      density,
      editing,
    }),
    [
      navigation,
      permissions,
      recordActions,
      fallbacks,
      settings,
      userId,
      orgNodeId,
      realtime,
      moduleRoutes,
      files,
      density,
      editing,
    ],
  );
  return <BlocksContext.Provider value={value}>{children}</BlocksContext.Provider>;
}

/** Keeps `collection` held on the shell's realtime registry while the caller is mounted. */
export function useHeldCollection(collection: string): void {
  const { realtime } = useBlocks();
  useEffect(() => {
    if (realtime === null || collection === '') {
      return undefined;
    }
    return realtime.hold(collection);
  }, [realtime, collection]);
}

export function useBlocks(): BlocksContextValue {
  const value = useContext(BlocksContext);
  if (value === null) {
    throw new Error('useBlocks: no BlocksProvider above this component');
  }
  return value;
}

export interface RouteLinkProps extends Omit<ComponentPropsWithRef<'a'>, 'href'> {
  readonly route: string;
  readonly params?: RouteParams | undefined;
  /**
   * The destination page's query (a core link's `query`, kn-protocol `kn.record-list.v1`
   * `$defs/link`): a related list's "show all" opens the child's list filtered (kn-dev spec p2/34
   * R9). It joins the `href` and goes to `navigate` as `options.query`.
   */
  readonly query?: Readonly<Record<string, string>> | undefined;
  readonly testId?: string | undefined;
}

/** `href` with `query` added; no query leaves it as it is. */
export function withQuery(href: string, query: Readonly<Record<string, string>> | undefined): string {
  const search = new URLSearchParams(query ?? {}).toString();
  return search === '' ? href : `${href}${href.includes('?') ? '&' : '?'}${search}`;
}

/**
 * A link to a route: a real `href` (open in a new tab works), and a plain click navigates
 * through the shell's router. Other props reach the `a` (a `Button asChild` passes its own).
 */
export function RouteLink({ route, params, query, testId, onClick, children, ...rest }: RouteLinkProps): ReactNode {
  const { navigation } = useBlocks();
  const t = useT();
  const outside = navigation.opensOutside === true;
  // Without a query the call stays `navigate(route, params)`, as before links carried one.
  const go = (): void =>
    query === undefined ? navigation.navigate(route, params) : navigation.navigate(route, params, { query });
  function handleClick(event: MouseEvent<HTMLAnchorElement>): void {
    onClick?.(event);
    if (event.defaultPrevented) {
      return;
    }
    if (outside) {
      // The page opens outside: never follow the `href` in place, whatever the modifiers.
      event.preventDefault();
      go();
      return;
    }
    if (event.button !== 0 || event.metaKey || event.ctrlKey || event.shiftKey || event.altKey) {
      return;
    }
    event.preventDefault();
    go();
  }
  return (
    <a data-testid={testId} {...rest} href={withQuery(navigation.href(route, params), query)} onClick={handleClick}>
      {children}
      {outside ? (
        <>
          <Icon name="external-link" className="ms-1 inline size-3" aria-hidden="true" />
          <VisuallyHidden>{t('blocks.link.openInKelta')}</VisuallyHidden>
        </>
      ) : null}
    </a>
  );
}
