// Test harness of the signed-in shell: a fake JSON:API behind the real `@kn/sdk` client, the seed
// route rows (`test/fixtures/`), the real router, chromes and registry, `@kn/shell-api`, and a
// `ShellValue` whose moves are recorded. Never imported by app code. A bundle's tests render its
// pages through it, with `bundles` loading the bundle's source (spec p2/09a).
import { BlocksProvider, type Files, type ModuleRouteRef, NO_FILES, type RecordAction } from '@kn/blocks';
import { createApiClient, type PrincipalPermissions, type UiMenuItems } from '@kn/sdk';
import { ApiProvider } from '@kn/sdk/react';
import { I18nProvider, Toaster } from '@kn/ui';
import { QueryClientProvider } from '@tanstack/react-query';
import { configure, render } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { createMemoryRouter, RouterProvider } from 'react-router';
import { vi } from 'vitest';
import menuFixture from '../../test/fixtures/ui-menus.json';
import routeFixture from '../../test/fixtures/ui-routes.json';
import categoryFixture from '../../test/fixtures/ui-setup-categories.json';
import { createQueryClient } from '../app/queryClient.ts';
import type { StartOutcome } from '../auth/impersonation.ts';
import type { IssuerAnswer, IssuerClient } from '../auth/issuerClient.ts';
import type { SwitchOutcome } from '../auth/switch.ts';
import {
  toCategoryRow,
  toRouteRow,
  type UiMenuRow,
  type UiRouteRow,
  type UiSetupCategoryRow,
  type UiSlotRow,
} from '../boot/loads.ts';
import { AppChrome } from '../chrome/AppChrome.tsx';
import { BareChrome } from '../chrome/parts.tsx';
import { createMessageCatalog, messageResolver } from '../i18n/messages.ts';
import { AccessDeniedRoute } from '../pages/AccessDenied.tsx';
import { NotFound } from '../pages/status.tsx';
import { type BundleKeys, buildRoutes, NO_BUNDLES, type PageRegistry } from '../router/build.tsx';

export type { BundleKeys };

import { RealtimeRegistryProvider, Registry } from '../realtime/provider.tsx';
import type { ViewWatchListener } from '../realtime/viewFrames.ts';
import { shellEditing } from '../router/editing.tsx';
import { PAGE_REGISTRY } from '../router/registry.ts';
import { RouteError, ShellRoot } from '../router/ShellRoot.tsx';
import { createRouteTable } from '../router/table.ts';
import { ShellProvider, type ShellValue } from '../shell/context.tsx';
import { ShellApiBridge } from '../shell/shellApi.tsx';
import type { UiTheme } from '../theme/apply.ts';
import { ThemeProvider } from '../theme/provider.tsx';
import { CoreRuntimeProvider } from '../views/CoreRuntimeProvider.tsx';
import { CONFIG, MemoryStorage, ORIGIN, recordingNavigation, SLUG } from './fakes.ts';

// A page waits for lazy chunks and the shared core's reads: on a loaded runner the default 1 s runs
// out while the view still loads, so give the queries room (as the setup bundle's harness does).
configure({ asyncUtilTimeout: 3_000 });

const notNull = <T,>(value: T | null): value is T => value !== null;

/** core's seeded menus as the manifest serves them to a caller holding `held`. */
export function seedMenus(
  rows: readonly UiRouteRow[],
  categories: readonly UiSetupCategoryRow[],
  held: Readonly<Record<string, boolean>>,
): readonly UiMenuRow[] {
  const open = rows.filter(
    (row) => row.permissions.length === 0 || row.permissions.some((name) => held[name] === true),
  );
  const titled = new Map(open.map((row) => [row.name, row.title]));
  const fill = (items: UiMenuItems): UiMenuItems =>
    items.flatMap((item) => {
      if (item.route !== undefined) {
        return titled.has(item.route) ? [{ ...item, label: item.label ?? titled.get(item.route) ?? item.key }] : [];
      }
      if (item.source !== 'setup-categories') {
        return item.source === undefined ? [item] : [];
      }
      return categories.flatMap((category) => {
        const children = open
          .filter((row) => row.setupCategory === category.name)
          .map((row) => ({ key: `${item.key}.${row.name}`, label: row.title ?? row.name, route: row.name }));
        return children.length === 0
          ? []
          : [{ key: `${item.key}.${category.name}`, label: category.displayName, children }];
      });
    });
  const seeded = menuFixture.records as unknown as readonly {
    name: string;
    displayName: string;
    region: string;
    items: UiMenuItems;
  }[];
  return seeded.map((row, index) => ({
    id: `menu-${index}`,
    name: row.name,
    displayName: row.displayName,
    region: row.region,
    sortOrder: index,
    items: fill(row.items),
  }));
}

/** core's seeded route rows, as boot loads them. */
export const SEED_ROUTES: readonly UiRouteRow[] = routeFixture.records
  .map((attributes, index) => toRouteRow({ id: `route-${index}`, attributes }))
  .filter(notNull);

export const SEED_CATEGORIES: readonly UiSetupCategoryRow[] = categoryFixture.records
  .map((attributes, index) => toCategoryRow({ id: `category-${index}`, attributes }))
  .filter(notNull);

/** Every permission a seeded route lists, held. */
export const ALL_SEED_PERMISSIONS: Readonly<Record<string, boolean>> = Object.fromEntries(
  SEED_ROUTES.flatMap((row) => row.permissions).map((name) => [name, true]),
);

export const WORKSPACE = { slug: SLUG, name: 'Acme Co' };

/** The signed-in principal's user id. */
export const USER_ID = '00000000-0000-7000-8000-000000000001';

export interface ApiRequest {
  readonly method: string;
  /** Under the workspace, without the query: `/api/collections`. */
  readonly path: string;
  readonly query: URLSearchParams;
  readonly body: unknown;
  /** The request's `Accept`. */
  readonly accept: string | null;
  /** The request's `If-Match`. */
  readonly ifMatch: string | null;
  /** The request's abort signal, when it has one. */
  readonly signal: AbortSignal | null;
}

export type ApiHandler = (request: ApiRequest) => Response | Promise<Response>;

/**
 * A JSON:API answer as kn-core sends it (spec p2/40): `application/vnd.api+json` (`@kn/sdk`
 * refuses a success in another type), and `jsonapi.version` on every document.
 */
export const jsonApi = (status: number, body?: unknown, headers: Record<string, string> = {}): Response =>
  new Response(
    body === undefined
      ? null
      : JSON.stringify(
          typeof body === 'object' && body !== null && !Array.isArray(body)
            ? { jsonapi: { version: '1.1' }, ...body }
            : body,
        ),
    { status, headers: { 'Content-Type': 'application/vnd.api+json', ...headers } },
  );

/**
 * One page holding every row: `meta.page` (D5) and pagination links path-absolute under the
 * workspace (D8: a link without the slug is refused). `total` defaults to the rows given.
 */
export const list = (data: readonly unknown[], path = '/api/records', total = data.length): Response => {
  const self = `/${SLUG}${path}?page[number]=1&page[size]=50`;
  return jsonApi(200, {
    data,
    meta: { page: { number: 1, size: 50, total, totalPages: Math.max(1, Math.ceil(total / 50)) } },
    links: { self, first: self, last: self, prev: null, next: null },
  });
};

/** `view-render.v1`'s effective limits, generous enough for any test tree. */
const VIEW_LIMITS = {
  maxBytes: 262144,
  maxNodes: 500,
  maxDepth: 32,
  maxSources: 12,
  maxActions: 64,
  maxSourceConcurrency: 4,
  maxSourcePageSize: 200,
  maxBindingSegments: 16,
  sourceTimeoutMs: 5000,
  maxActionsPerEvent: 8,
};

/**
 * The tab's view watches behind a socket that acks each one: `wrap` gives them to `renderShell`.
 * `close` ends every open watch with `view.invalidated`, `unavailable` with `view.unavailable`.
 */
export function liveWatches() {
  const listeners = new Map<string, ViewWatchListener>();
  const registry = new Registry();
  registry.attach({
    add: () => undefined,
    remove: () => undefined,
    watchView: (view, listener) => {
      listeners.set(view, listener);
      queueMicrotask(() => listener({ kind: 'acked' }));
      return () => {
        if (listeners.get(view) === listener) {
          listeners.delete(view);
        }
      };
    },
  });
  const end = (event: Parameters<ViewWatchListener>[0]) => {
    for (const [view, listener] of [...listeners]) {
      listeners.delete(view);
      listener(event);
    }
  };
  return {
    wrap: (children: ReactNode) => (
      <RealtimeRegistryProvider registry={registry} watch>
        {children}
      </RealtimeRegistryProvider>
    ),
    watched: () => [...listeners.keys()].sort(),
    close: (reason: 'refresh' | 'access' | 'resync') => end({ kind: 'invalidated', reason }),
    unavailable: () => end({ kind: 'unavailable' }),
  };
}

/** A `view-renders` answer of `name` (spec p2/29 → Render), its `contentHash` from `hash`. */
export function viewRender(name: string, area: 'app' | 'setup', definition: unknown, hash = 'a'): Response {
  return jsonApi(200, {
    data: {
      type: 'view-renders',
      id: name,
      attributes: { contractVersion: 1, viewVersion: 1, area, contentHash: hash.repeat(64).slice(0, 64), definition },
      meta: {
        viewStamp: {
          subjectId: 'subject',
          tenantId: 'tenant',
          authzRevision: '1',
          catalogGeneration: '1',
          limitGeneration: '1',
          globalGeneration: '1',
        },
        effectiveLimits: VIEW_LIMITS,
      },
    },
  });
}

/** A `ui-message-catalogs` answer (kn-dev spec p2/41 → Copy → Delivery). */
export const messageCatalog = (messages: Readonly<Record<string, unknown>> = {}, locale = 'en'): Response =>
  jsonApi(200, { data: { type: 'ui-message-catalogs', id: locale, attributes: { locale, messages } } });

export const apiError = (status: number, code: string, detail = code, pointer?: string): Response =>
  jsonApi(status, {
    errors: [{ status: String(status), code, detail, ...(pointer === undefined ? {} : { source: { pointer } }) }],
  });

/**
 * The caller's own setting values as kn-core serves them (`/api/me/setting-values`, kn-dev spec
 * p2/23): `GET ?filter[key]=`, `POST` (201, or 409 `CONFLICT` with `meta.id` when the key has a
 * value), `PATCH /{id}` (`value` only) and `DELETE /{id}`. `values` is the store, by key.
 */
export function ownSettingValues(initial: Readonly<Record<string, unknown>> = {}) {
  const values = new Map<string, { readonly id: string; value: unknown }>();
  let next = 0;
  const add = (key: string, value: unknown) => {
    next += 1;
    const entry = { id: `00000000-0000-7000-8000-${String(next).padStart(12, '0')}`, value };
    values.set(key, entry);
    return entry;
  };
  for (const [key, value] of Object.entries(initial)) {
    add(key, value);
  }
  const path = '/api/me/setting-values';
  const resource = (key: string, entry: { readonly id: string; value: unknown }) => ({
    type: 'setting-values',
    id: entry.id,
    attributes: { key, value: entry.value },
    links: { self: `/${SLUG}${path}/${entry.id}` },
  });
  const byId = (id: string | undefined) => [...values.entries()].find(([, entry]) => entry.id === id);
  const idOf = (request: ApiRequest) => request.path.slice(path.length + 1);
  const routes: Record<string, ApiHandler> = {
    [`GET ${path}`]: (request) => {
      const key = request.query.get('filter[key]');
      return list(
        [...values.entries()].filter(([name]) => key === null || name === key).map(([name, e]) => resource(name, e)),
        path,
      );
    },
    [`POST ${path}`]: (request) => {
      const attributes = (request.body as { data: { attributes: { key: string; value: unknown } } }).data.attributes;
      const stored = values.get(attributes.key);
      if (stored !== undefined) {
        return jsonApi(409, {
          errors: [{ status: '409', code: 'CONFLICT', detail: 'stored', meta: { requestId: 'r', id: stored.id } }],
        });
      }
      return jsonApi(201, { data: resource(attributes.key, add(attributes.key, attributes.value)) });
    },
  };
  // `PATCH` and `DELETE` of one value: the fake API routes by exact path, so the handlers are
  // looked up by id at call time.
  const one =
    (method: 'PATCH' | 'DELETE'): ApiHandler =>
    (request) => {
      const found = byId(idOf(request));
      if (found === undefined) {
        return apiError(404, 'NOT_FOUND');
      }
      const [key, entry] = found;
      if (method === 'DELETE') {
        values.delete(key);
        return jsonApi(204);
      }
      entry.value = (request.body as { data: { attributes: { value: unknown } } }).data.attributes.value;
      return jsonApi(200, { data: resource(key, entry) });
    };
  return { values, routes, patch: one('PATCH'), remove: one('DELETE'), prefix: `${path}/` };
}

/**
 * A fake API by `METHOD /api/path` (e.g. `GET /api/collections`); every request is recorded.
 * An unrouted request answers 404 `NOT_FOUND`.
 */
export function fakeApi(
  routes: Readonly<Record<string, ApiHandler>> = {},
  own: ReturnType<typeof ownSettingValues> = ownSettingValues(),
) {
  const requests: ApiRequest[] = [];
  const prefix = `/${SLUG}`;
  const fetchImpl = vi.fn(async (input: RequestInfo | URL, init: RequestInit = {}) => {
    const url = new URL(typeof input === 'string' ? input : input instanceof URL ? input.toString() : input.url);
    const path = url.pathname.startsWith(prefix) ? url.pathname.slice(prefix.length) : url.pathname;
    const text = typeof init.body === 'string' ? init.body : '';
    const request: ApiRequest = {
      method: init.method ?? 'GET',
      path,
      query: url.searchParams,
      body: text === '' ? undefined : JSON.parse(text),
      accept: new Headers(init.headers).get('Accept'),
      ifMatch: new Headers(init.headers).get('If-Match'),
      signal: init.signal ?? null,
    };
    requests.push(request);
    const handler =
      routes[`${request.method} ${path}`] ??
      own.routes[`${request.method} ${path}`] ??
      (path.startsWith(own.prefix) && request.method === 'PATCH' ? own.patch : undefined) ??
      (path.startsWith(own.prefix) && request.method === 'DELETE' ? own.remove : undefined);
    return handler === undefined ? apiError(404, 'NOT_FOUND') : handler(request);
  });
  const client = createApiClient({
    slug: SLUG,
    origin: ORIGIN,
    timeoutMs: () => 5_000,
    fetch: fetchImpl as unknown as typeof fetch,
    sleep: () => Promise.resolve(),
  });
  return { client, requests, own };
}

export const answer = (status: number, body?: unknown, requestId: string | null = null): IssuerAnswer => ({
  status,
  body,
  requestId,
});

export interface ShellOptions {
  readonly api?: Readonly<Record<string, ApiHandler>>;
  readonly rows?: readonly UiRouteRow[];
  readonly categories?: readonly UiSetupCategoryRow[];
  readonly menus?: readonly UiMenuRow[];
  readonly favorites?: UiMenuRow | null;
  readonly slotAssignments?: readonly UiSlotRow[];
  readonly system?: Readonly<Record<string, boolean>>;
  readonly objectPermissions?: PrincipalPermissions['objectPermissions'];
  readonly fieldPermissions?: PrincipalPermissions['fieldPermissions'];
  readonly settings?: Readonly<Record<string, unknown>>;
  /** The caller's stored own values (`/api/me/setting-values`), by key. */
  readonly ownValues?: Readonly<Record<string, unknown>>;
  /** The manifest's theme (kn-dev spec p2/23), null by default. */
  readonly theme?: UiTheme | null;
  /** The browser's `matchMedia`; by default nothing prefers dark. */
  readonly matchMedia?: (query: string) => MediaQueryList;
  readonly issuer?: Partial<IssuerClient>;
  readonly localStorage?: MemoryStorage;
  readonly email?: string | null;
  /** Around the router, where `Workspace` puts the realtime provider. */
  readonly wrap?: (children: ReactNode) => ReactNode;
  /** The tab is in safe mode (kn-dev spec p2/41). */
  readonly safeMode?: boolean;
  /** The manifest's `safeModeAvailable`. */
  readonly safeModeAvailable?: boolean;
  /** The manifest's `managedByGit`. */
  readonly managedByGit?: 'off' | 'warn' | 'block';
  /** The manifest's `home`. */
  readonly home?: string | null;
  /** The manifest's `moduleRoutes`. */
  readonly moduleRoutes?: readonly ModuleRouteRef[];
  /** The manifest's `messagesVersion`. */
  readonly messagesVersion?: string | null;
  /** The data catalog boot read (`GET /api/ui/messages`): the app's copy, such as the approval actions'. */
  readonly messages?: Readonly<Record<string, string>>;
  /** `/api/me`'s `meta.impersonation` (kn-dev spec p10/14 R50). */
  impersonation?: NonNullable<ShellValue['principal']['impersonation']>;
  /** The principal's user id; null as for a principal without a user row. */
  readonly userId?: string | null;
  /** `/api/me`'s `orgAssignment` (kn-dev spec p9/02 R27). */
  readonly orgAssignmentId?: string | null;
  /** `/api/me`'s `orgNode` as served, the root's included (kn-dev spec p9/13 R5). */
  readonly bindingNodeId?: string | null;
  /** `/api/me` `timeZone` (kn-dev spec p2/43 Q1). */
  readonly timeZone?: string | null;
  /** `/api/me` `locale` (kn-dev spec p8/14 R29). */
  readonly locale?: string | null;
}

/** A `MediaQueryList` that never changes. */
export function staticMedia(query: string, matches: boolean): MediaQueryList {
  return {
    matches,
    media: query,
    onchange: null,
    addEventListener: () => undefined,
    removeEventListener: () => undefined,
    addListener: () => undefined,
    removeListener: () => undefined,
    dispatchEvent: () => false,
  };
}

/** A `ShellValue` with recorded moves, the fake API's client and a QueryClient. */
export function testShell(options: ShellOptions = {}) {
  const storage = options.localStorage ?? new MemoryStorage();
  const navigation = recordingNavigation();
  const signOut = vi.fn();
  const reauthenticate = vi.fn();
  const switchAssignment = vi.fn(async (): Promise<SwitchOutcome> => ({ kind: 'switched' }));
  const startImpersonation = vi.fn(async (): Promise<StartOutcome> => ({ kind: 'failed' }));
  const endImpersonation = vi.fn(async () => true);
  const issuer: IssuerClient = {
    changePassword: vi.fn(async () => answer(204)),
    mintClaimLink: vi.fn(async () => answer(500)),
    inviteUser: vi.fn(async () => answer(500)),
    resetUserPassword: vi.fn(async () => answer(500)),
    unlockUser: vi.fn(async () => answer(500)),
    requestEmailVerification: vi.fn(async () => answer(500)),
    listConnectedAppSecrets: vi.fn(async () => answer(500)),
    mintConnectedAppSecret: vi.fn(async () => answer(500)),
    deleteConnectedAppSecret: vi.fn(async () => answer(500)),
    listConnectedAppGrants: vi.fn(async () => answer(500)),
    revokeConnectedAppGrant: vi.fn(async () => answer(500)),
    listMfaFactors: vi.fn(async () => answer(500)),
    resetMfaFactor: vi.fn(async () => answer(500)),
    listAppConsents: vi.fn(async () => answer(500)),
    withdrawAppConsent: vi.fn(async () => answer(500)),
    listDeviceSessions: vi.fn(async () => answer(500)),
    deleteDeviceSession: vi.fn(async () => answer(500)),
    signOutEverywhere: vi.fn(async () => answer(500)),
    decideDevice: vi.fn(async () => answer(500)),
    startImpersonation: vi.fn(async () => answer(500)),
    endImpersonation: vi.fn(async () => answer(204)),
    ...options.issuer,
  };
  const api = fakeApi(options.api, ownSettingValues(options.ownValues));
  const catalog = createMessageCatalog();
  if (options.messages !== undefined) {
    catalog.replace(options.messages);
  }
  const shell: ShellValue = {
    config: CONFIG,
    workspace: WORKSPACE,
    principal: {
      userId: options.userId === undefined ? USER_ID : options.userId,
      email: 'admin@example.com',
      displayName: 'Ada Admin',
      profileId: null,
      orgAssignmentId: options.orgAssignmentId ?? null,
      orgNodeId: null,
      bindingNodeId: options.bindingNodeId ?? null,
      timeZone: options.timeZone ?? null,
      locale: options.locale ?? null,
      ...(options.impersonation === undefined ? {} : { impersonation: options.impersonation }),
    },
    email: options.email === undefined ? 'admin@example.com' : options.email,
    permissions: {
      systemPermissions: { ...(options.system ?? ALL_SEED_PERMISSIONS) },
      objectPermissions: options.objectPermissions ?? {},
      fieldPermissions: options.fieldPermissions ?? {},
    },
    settings: options.settings ?? {},
    routes: createRouteTable(options.rows ?? SEED_ROUTES),
    setupCategories: options.categories ?? SEED_CATEGORIES,
    menus:
      options.menus ??
      seedMenus(
        options.rows ?? SEED_ROUTES,
        options.categories ?? SEED_CATEGORIES,
        options.system ?? ALL_SEED_PERMISSIONS,
      ),
    favorites: options.favorites ?? null,
    slotAssignments: options.slotAssignments ?? [],
    issuer,
    apiFor: () => api.client,
    localStorage: storage,
    navigation,
    addMessages: catalog.add,
    replaceMessages: catalog.replace,
    messageText: messageResolver(catalog.messages),
    messages: catalog.messages,
    messagesChanged: catalog.subscribe,
    messagesVersion: options.messagesVersion ?? null,
    safeMode: options.safeMode ?? false,
    safeModeAvailable: options.safeModeAvailable ?? false,
    managedByGit: options.managedByGit ?? 'off',
    home: options.home === undefined ? 'core.app' : options.home,
    moduleRoutes: options.moduleRoutes ?? [],
    // The shared core's manifest (kn-dev spec p2/46): the flat form, as the core installs it.
    manifestDocument: {
      routes: options.rows ?? SEED_ROUTES,
      slotAssignments: options.slotAssignments ?? [],
      moduleRoutes: options.moduleRoutes ?? [],
      safeModeAvailable: options.safeModeAvailable ?? false,
      home: options.home === undefined ? 'core.app' : options.home,
      theme: options.theme ?? null,
    },
    enterSafeMode: vi.fn(),
    exitSafeMode: vi.fn(),
    now: () => Date.now(),
    signOut,
    reauthenticate,
    switchAssignment,
    startImpersonation,
    endImpersonation,
    refreshMe: vi.fn(async () => undefined),
  };
  const queryClient = createQueryClient();
  return {
    shell,
    issuer,
    storage,
    navigation,
    signOut,
    reauthenticate,
    switchAssignment,
    startImpersonation,
    endImpersonation,
    messages: catalog.messages,
    requests: api.requests,
    client: api.client,
    ownValues: api.own.values,
    theme: options.theme ?? null,
    themeEnv: {
      storage,
      root: document.documentElement,
      matchMedia: options.matchMedia ?? ((query: string) => staticMedia(query, false)),
    },
    queryClient,
  };
}

/** The providers above the router, as `Workspace` stacks them. */
function Providers({
  harness,
  children,
}: {
  readonly harness: ReturnType<typeof testShell>;
  readonly children: ReactNode;
}): ReactNode {
  return (
    <I18nProvider messages={harness.messages}>
      <ShellProvider value={harness.shell}>
        <ShellApiBridge>
          <ApiProvider client={harness.client}>
            <ThemeProvider
              slug={harness.shell.workspace.slug}
              theme={harness.theme}
              settings={harness.shell.settings}
              env={harness.themeEnv}
            >
              <QueryClientProvider client={harness.queryClient}>{children}</QueryClientProvider>
            </ThemeProvider>
          </ApiProvider>
        </ShellApiBridge>
      </ShellProvider>
      <Toaster />
    </I18nProvider>
  );
}

/** Renders the signed-in shell at `path` (under the workspace) with the real route tree. */
export function renderShell(
  path: string,
  options: ShellOptions & { readonly registry?: PageRegistry; readonly bundles?: BundleKeys } = {},
) {
  const harness = testShell(options);
  const router = createMemoryRouter(
    buildRoutes(harness.shell.routes, {
      registry: options.registry ?? PAGE_REGISTRY,
      bundles: options.bundles ?? NO_BUNDLES,
      layouts: { app: <AppChrome />, none: <BareChrome /> },
      root: <ShellRoot />,
      error: <RouteError />,
      shellPath: <p data-testid="shell-path" />,
    }),
    { initialEntries: [`/${SLUG}${path}`], basename: `/${SLUG}` },
  );
  const user = userEvent.setup();
  // A new `shell` object, as a new principal gives `Workspace`: rerender with `tree()`.
  const tree = (): ReactNode => (
    <Providers harness={{ ...harness, shell: { ...harness.shell } }}>
      {(options.wrap ?? same)(<RouterProvider router={router} />)}
    </Providers>
  );
  const view = render(tree());
  return { ...harness, ...view, router, user, tree };
}

const same = (children: ReactNode): ReactNode => children;

const NO_NAVIGATION = {
  href: () => '#',
  navigate: () => undefined,
  openExternal: () => undefined,
};
const FALLBACKS = { Forbidden: AccessDeniedRoute, NotFound };

/** Renders one component with the shell's providers and a memory router, outside the route tree. */
export function renderWithShell(
  ui: ReactNode,
  options: ShellOptions & {
    readonly recordActions?: Readonly<Record<string, RecordAction>>;
    /** The host's files; default none. */
    readonly files?: Files;
  } = {},
) {
  const harness = testShell(options);
  const router = createMemoryRouter(
    [
      {
        path: '*',
        element: (
          <BlocksProvider
            navigation={NO_NAVIGATION}
            permissions={harness.shell.permissions}
            recordActions={options.recordActions ?? {}}
            fallbacks={FALLBACKS}
            settings={harness.shell.settings}
            userId={harness.shell.principal.userId}
            orgNodeId={harness.shell.principal.bindingNodeId}
            files={options.files ?? NO_FILES}
            editing={shellEditing(harness.shell.workspace.slug, window.sessionStorage)}
          >
            <CoreRuntimeProvider>{ui}</CoreRuntimeProvider>
          </BlocksProvider>
        ),
      },
    ],
    { initialEntries: ['/'] },
  );
  const user = userEvent.setup();
  const view = render(
    <Providers harness={harness}>
      <RouterProvider router={router} />
    </Providers>,
  );
  return { ...harness, ...view, router, user };
}
