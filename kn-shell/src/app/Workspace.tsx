// A signed-in workspace (boot step 7, Ready): the session upkeep, the workspace's API client and
// QueryClient, what every page reads from the shell, and the router built from its `ui-routes`
// under the basename `/{slug}`.
import { ApiProvider, createApiClient } from '@kn/sdk';
import { QueryClientProvider } from '@tanstack/react-query';
import { type ReactNode, useEffect, useMemo } from 'react';
import { createBrowserRouter } from 'react-router';
import { RouterProvider } from 'react-router/dom';
import { createIssuerClient } from '../auth/issuerClient.ts';
import { signOut } from '../auth/logout.ts';
import type { PageNavigation } from '../auth/navigation.ts';
import { peekSession, sessionEmail } from '../auth/storage.ts';
import { type SignedInSessionDeps, useSignedInSession } from '../auth/useSignedInSession.ts';
import type { BootState } from '../boot/machine.ts';
import { AppChrome } from '../chrome/AppChrome.tsx';
import { BareChrome } from '../chrome/parts.tsx';
import { SetupChrome } from '../chrome/SetupChrome.tsx';
import { RECORD_ACTIONS } from '../core/actions.ts';
import { buildRoutes } from '../router/build.tsx';
import { PAGE_REGISTRY } from '../router/registry.ts';
import { RouteError, ShellRoot } from '../router/ShellRoot.tsx';
import { createRouteTable } from '../router/table.ts';
import { ShellProvider, type ShellValue } from '../shell/context.tsx';
import { toSdkPermissions } from '../shell/permissions.ts';
import type { AppDeps } from './deps.ts';
import { createQueryClient } from './queryClient.ts';

export type ReadyState = Extract<BootState, { kind: 'ready' }>;

/** `/{slug}/login` and the callback belong to boot: a client-side move there loads the page. */
function ShellPathReload({ navigation }: { readonly navigation: PageNavigation }): ReactNode {
  useEffect(() => {
    navigation.replace(window.location.href);
  }, [navigation]);
  return null;
}

export function Workspace({ state, deps }: { readonly state: ReadyState; readonly deps: AppDeps }): ReactNode {
  const { config, workspace, session, loads } = state;
  const slug = workspace.slug;

  const sessionDeps = useMemo<SignedInSessionDeps>(
    () => ({ ...deps, currentPath: () => `${window.location.pathname}${window.location.search}` }),
    [deps],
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
      identity: loads.identity,
      email: loads.identity.email ?? sessionEmail(peekSession(deps.localStorage, slug)),
      permissions: toSdkPermissions(loads.permissions),
      routes: createRouteTable(loads.routes),
      setupCategories: loads.setupCategories,
      issuer: createIssuerClient(config, slug, {
        fetch: deps.fetch,
        timeoutMs: deps.timeoutMs,
        accessToken: () => session.accessToken(),
      }),
      apiFor: deps.apiFor,
      localStorage: deps.localStorage,
      navigation: deps.navigation,
      now: deps.now,
      signOut: () => void signOut(config, slug, deps),
    }),
    [config, workspace, loads, slug, deps, session],
  );

  const router = useMemo(
    () =>
      createBrowserRouter(
        buildRoutes(shell.routes, {
          registry: PAGE_REGISTRY,
          layouts: { app: <AppChrome />, setup: <SetupChrome />, none: <BareChrome /> },
          root: <ShellRoot recordActions={RECORD_ACTIONS} />,
          error: <RouteError />,
          shellPath: <ShellPathReload navigation={deps.navigation} />,
        }),
        { basename: `/${encodeURIComponent(slug)}` },
      ),
    [shell.routes, slug, deps.navigation],
  );

  return (
    <ShellProvider value={shell}>
      <ApiProvider client={client}>
        <QueryClientProvider client={queryClient}>
          <RouterProvider router={router} />
        </QueryClientProvider>
      </ApiProvider>
    </ShellProvider>
  );
}
