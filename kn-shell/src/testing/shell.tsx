// Test harness of the signed-in shell: a fake JSON:API behind the real `@kn/sdk` client, the seed
// route rows (`test/fixtures/`), the real router, chromes and registry, `@kn/shell-api`, and a
// `ShellValue` whose moves are recorded. Never imported by app code. A bundle's tests render its
// pages through it, with `bundles` loading the bundle's source (spec p2/09a).
import { BlocksProvider, type RecordAction } from '@kn/blocks';
import { createApiClient, type PrincipalPermissions, type UiMenuItems } from '@kn/sdk';
import { ApiProvider } from '@kn/sdk/react';
import { I18nProvider, Toaster } from '@kn/ui';
import { QueryClientProvider } from '@tanstack/react-query';
import { render } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { createMemoryRouter, RouterProvider } from 'react-router';
import { vi } from 'vitest';
import menuFixture from '../../test/fixtures/ui-menus.json';
import routeFixture from '../../test/fixtures/ui-routes.json';
import categoryFixture from '../../test/fixtures/ui-setup-categories.json';
import { createQueryClient } from '../app/queryClient.ts';
import type { IssuerAnswer, IssuerClient } from '../auth/issuerClient.ts';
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
import { createMessageCatalog } from '../i18n/messages.ts';
import { AccessDeniedRoute } from '../pages/AccessDenied.tsx';
import { NotFound } from '../pages/status.tsx';
import { type BundleKeys, buildRoutes, NO_BUNDLES, type PageRegistry } from '../router/build.tsx';

export type { BundleKeys };

import { PAGE_REGISTRY } from '../router/registry.ts';
import { RouteError, ShellRoot } from '../router/ShellRoot.tsx';
import { createRouteTable } from '../router/table.ts';
import { ShellProvider, type ShellValue } from '../shell/context.tsx';
import { ShellApiBridge } from '../shell/shellApi.tsx';
import { CONFIG, MemoryStorage, ORIGIN, recordingNavigation, SLUG } from './fakes.ts';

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

export interface ApiRequest {
  readonly method: string;
  /** Under the workspace, without the query: `/api/collections`. */
  readonly path: string;
  readonly query: URLSearchParams;
  readonly body: unknown;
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

export const apiError = (status: number, code: string, detail = code, pointer?: string): Response =>
  jsonApi(status, {
    errors: [{ status: String(status), code, detail, ...(pointer === undefined ? {} : { source: { pointer } }) }],
  });

/**
 * A fake API by `METHOD /api/path` (e.g. `GET /api/collections`); every request is recorded.
 * An unrouted request answers 404 `NOT_FOUND`.
 */
export function fakeApi(routes: Readonly<Record<string, ApiHandler>> = {}) {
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
    };
    requests.push(request);
    const handler = routes[`${request.method} ${path}`];
    return handler === undefined ? apiError(404, 'NOT_FOUND') : handler(request);
  });
  const client = createApiClient({
    slug: SLUG,
    origin: ORIGIN,
    timeoutMs: () => 5_000,
    fetch: fetchImpl as unknown as typeof fetch,
    sleep: () => Promise.resolve(),
  });
  return { client, requests };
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
  readonly settings?: Readonly<Record<string, unknown>>;
  readonly issuer?: Partial<IssuerClient>;
  readonly localStorage?: MemoryStorage;
  readonly email?: string | null;
  /** Around the router, where `Workspace` puts the realtime provider. */
  readonly wrap?: (children: ReactNode) => ReactNode;
}

/** A `ShellValue` with recorded moves, the fake API's client and a QueryClient. */
export function testShell(options: ShellOptions = {}) {
  const storage = options.localStorage ?? new MemoryStorage();
  const navigation = recordingNavigation();
  const signOut = vi.fn();
  const issuer: IssuerClient = {
    changePassword: vi.fn(async () => answer(204)),
    mintClaimLink: vi.fn(async () => answer(500)),
    inviteUser: vi.fn(async () => answer(500)),
    resetUserPassword: vi.fn(async () => answer(500)),
    ...options.issuer,
  };
  const api = fakeApi(options.api);
  const catalog = createMessageCatalog();
  const shell: ShellValue = {
    config: CONFIG,
    workspace: WORKSPACE,
    principal: {
      userId: '00000000-0000-7000-8000-000000000001',
      email: 'admin@example.com',
      displayName: 'Ada Admin',
      profileId: null,
    },
    email: options.email === undefined ? 'admin@example.com' : options.email,
    permissions: {
      systemPermissions: { ...(options.system ?? ALL_SEED_PERMISSIONS) },
      objectPermissions: options.objectPermissions ?? {},
      fieldPermissions: {},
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
    now: () => Date.now(),
    signOut,
  };
  const queryClient = createQueryClient();
  return {
    shell,
    issuer,
    storage,
    navigation,
    signOut,
    messages: catalog.messages,
    requests: api.requests,
    client: api.client,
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
            <QueryClientProvider client={harness.queryClient}>{children}</QueryClientProvider>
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
};
const FALLBACKS = { Forbidden: AccessDeniedRoute, NotFound };

/** Renders one component with the shell's providers and a memory router, outside the route tree. */
export function renderWithShell(
  ui: ReactNode,
  options: ShellOptions & { readonly recordActions?: Readonly<Record<string, RecordAction>> } = {},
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
          >
            {ui}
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
