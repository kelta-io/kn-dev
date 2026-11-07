// A signed-in workspace (boot step 7, Ready): the session upkeep, the workspace's API client and
// QueryClient, what every page reads from the shell, and the router built from its `ui-routes`
// under the basename `/{slug}`.
import { createApiClient } from '@kn/sdk';
import { ApiProvider } from '@kn/sdk/react';
import type { Messages } from '@kn/ui';
import { QueryClientProvider } from '@tanstack/react-query';
import { type ReactNode, useEffect, useMemo } from 'react';
import { createBrowserRouter } from 'react-router';
import { RouterProvider } from 'react-router/dom';
import { createIssuerClient } from '../auth/issuerClient.ts';
import { signOut } from '../auth/logout.ts';
import type { PageNavigation } from '../auth/navigation.ts';
import { peekSession, sessionEmail } from '../auth/storage.ts';
import { createTokenChanges } from '../auth/tokenChanges.ts';
import { type SignedInSessionDeps, useSignedInSession } from '../auth/useSignedInSession.ts';
import { BUNDLE_MAP, SHARED_MODULES } from '../boot/bundleMap.ts';
import { createBundleLoader } from '../boot/bundles.ts';
import type { BootState } from '../boot/machine.ts';
import { AppChrome } from '../chrome/AppChrome.tsx';
import { BareChrome } from '../chrome/parts.tsx';
import { realtimeUrl } from '../realtime/client.ts';
import { RealtimeProvider } from '../realtime/provider.tsx';
import { type BundleKeys, buildRoutes } from '../router/build.tsx';
import { PAGE_REGISTRY } from '../router/registry.ts';
import { RouteError, ShellRoot } from '../router/ShellRoot.tsx';
import { createRouteTable } from '../router/table.ts';
import { holds, ShellProvider, type ShellValue } from '../shell/context.tsx';
import { toSdkPermissions } from '../shell/permissions.ts';
import { ShellApiBridge } from '../shell/shellApi.tsx';
import type { AppDeps } from './deps.ts';
import { createQueryClient } from './queryClient.ts';

/** The realtime socket's route needs it (spec p2/02 S6): without it the tab opens no socket. */
const API_ACCESS = 'API_ACCESS';

export type ReadyState = Extract<BootState, { kind: 'ready' }>;

/** `/{slug}/login` and the callback belong to boot: a client-side move there loads the page. */
function ShellPathReload({ navigation }: { readonly navigation: PageNavigation }): ReactNode {
  useEffect(() => {
    navigation.replace(window.location.href);
  }, [navigation]);
  return null;
}

export function Workspace({
  state,
  deps,
  addMessages,
}: {
  readonly state: ReadyState;
  readonly deps: AppDeps;
  readonly addMessages: (messages: Messages) => void;
}): ReactNode {
  const { config, workspace, session, loads } = state;
  const slug = workspace.slug;

  const tokenFeed = useMemo(() => createTokenChanges(slug, deps.window), [slug, deps.window]);
  const sessionDeps = useMemo<SignedInSessionDeps>(
    () => ({
      ...deps,
      currentPath: () => `${window.location.pathname}${window.location.search}`,
      onRefreshed: () => tokenFeed.notify(),
    }),
    [deps, tokenFeed],
  );
  useSignedInSession(config, slug, sessionDeps);

  const client = useMemo(
    () => createApiClient({ slug, origin: deps.origin, timeoutMs: deps.timeoutMs, fetch: deps.fetch, session }),
    [slug, deps, session],
  );
  const queryClient = useMemo(() => createQueryClient(), []);

  const shell = useMemo<ShellValue>(
    () => ({
      config,
      workspace,
      principal: loads.principal,
      email: loads.principal.email ?? sessionEmail(peekSession(deps.localStorage, slug)),
      permissions: toSdkPermissions(loads.permissions),
      settings: loads.settings,
      routes: createRouteTable(loads.routes),
      setupCategories: loads.setupCategories,
      menus: loads.menus,
      favorites: loads.favorites,
      slotAssignments: loads.slotAssignments,
      issuer: createIssuerClient(config, slug, {
        fetch: deps.fetch,
        timeoutMs: deps.timeoutMs,
        accessToken: () => session.accessToken(),
      }),
      apiFor: deps.apiFor,
      localStorage: deps.localStorage,
      navigation: deps.navigation,
      addMessages,
      now: deps.now,
      signOut: () => void signOut(config, slug, deps),
    }),
    [config, workspace, loads, slug, deps, session, addMessages],
  );

  // One loader per workspace: its manifests and modules are kept for the page's life (spec p2/09a).
  const bundles = useMemo<BundleKeys>(() => {
    const loader = createBundleLoader(BUNDLE_MAP, SHARED_MODULES, deps.bundles);
    return { kindOf: (key) => loader.bundleFor(key)?.exposes[key], load: (key) => loader.loadExpose(key) };
  }, [deps.bundles]);

  const router = useMemo(
    () =>
      createBrowserRouter(
        buildRoutes(shell.routes, {
          registry: PAGE_REGISTRY,
          bundles,
          layouts: { app: <AppChrome />, none: <BareChrome /> },
          root: <ShellRoot />,
          error: <RouteError />,
          shellPath: <ShellPathReload navigation={deps.navigation} />,
        }),
        { basename: `/${encodeURIComponent(slug)}` },
      ),
    [shell.routes, slug, deps.navigation, bundles],
  );

  return (
    <ShellProvider value={shell}>
      <ShellApiBridge>
        <ApiProvider client={client}>
          <QueryClientProvider client={queryClient}>
            <RealtimeProvider
              slug={slug}
              url={realtimeUrl(deps.origin, slug)}
              enabled={holds(shell.permissions, API_ACCESS)}
              token={session}
              tokenChanges={tokenFeed.subscribe}
            >
              <RouterProvider router={router} />
            </RealtimeProvider>
          </QueryClientProvider>
        </ApiProvider>
      </ShellApiBridge>
    </ShellProvider>
  );
}
