// A signed-in workspace (boot step 7, Ready): the session upkeep, the workspace's API client and
// QueryClient, what every page reads from the shell, the theme (kn-dev spec p2/23), and the router
// built from its `ui-routes` under the basename `/{slug}` (`/` on a custom host, kn-dev spec p9/10 R26). The router is created once: a changed manifest swaps its routes in
// place (spec p2/33 R29).
import { createApiClient } from '@kn/sdk';
import { ApiProvider } from '@kn/sdk/react';
import { QueryClientProvider } from '@tanstack/react-query';
import { type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { createBrowserRouter } from 'react-router';
import { RouterProvider } from 'react-router/dom';
import {
  currentImpersonation,
  endImpersonation,
  startImpersonation,
  subscribeImpersonation,
} from '../auth/impersonation.ts';
import { createIssuerClient } from '../auth/issuerClient.ts';
import { reauthenticate } from '../auth/login.ts';
import { signOut } from '../auth/logout.ts';
import type { PageNavigation } from '../auth/navigation.ts';
import { peekSession, sessionEmail } from '../auth/storage.ts';
import { switchAssignment } from '../auth/switch.ts';
import { createTokenChanges } from '../auth/tokenChanges.ts';
import { type SignedInSessionDeps, useSignedInSession } from '../auth/useSignedInSession.ts';
import { BUNDLE_MAP, SHARED_MODULES } from '../boot/bundleMap.ts';
import { createBundleLoader } from '../boot/bundles.ts';
import { readMe, reloadManifest } from '../boot/loads.ts';
import type { BootState } from '../boot/machine.ts';
import { forgetSafeMode, withSafeModeParam } from '../boot/safeMode.ts';
import { workspaceRoot } from '../boot/tenant.ts';
import { AppChrome } from '../chrome/AppChrome.tsx';
import { ImpersonationBanner } from '../chrome/ImpersonationBanner.tsx';
import { BareChrome } from '../chrome/parts.tsx';
import { SafeModeBanner } from '../chrome/safeMode.tsx';
import { type createMessageCatalog, messageResolver } from '../i18n/messages.ts';
import { realtimeUrl } from '../realtime/client.ts';
import { RealtimeProvider } from '../realtime/provider.tsx';
import { type BuildOptions, type BundleKeys, buildRoutes } from '../router/build.tsx';
import { ManifestContext, ManifestWatcher, recheckMs } from '../router/manifest.ts';
import { swapRoutes } from '../router/rebuild.ts';
import { PAGE_REGISTRY } from '../router/registry.ts';
import { RouteError, ShellRoot } from '../router/ShellRoot.tsx';
import { createRouteTable } from '../router/table.ts';
import { holds, ShellProvider, type ShellValue } from '../shell/context.tsx';
import { toSdkPermissions } from '../shell/permissions.ts';
import { ShellApiBridge } from '../shell/shellApi.tsx';
import { ThemeProvider } from '../theme/provider.tsx';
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

/** The app's message catalog: bundles add to it, the data catalog replaces in it. */
export type MessageCatalog = ReturnType<typeof createMessageCatalog>;

/** The current page under the workspace with the safe-mode parameter set or removed. */
function safeModeUrl(on: boolean): string {
  return `${window.location.pathname}${withSafeModeParam(window.location.search, on)}${window.location.hash}`;
}

export function Workspace({
  state,
  deps,
  catalog,
  reboot,
}: {
  readonly state: ReadyState;
  readonly deps: AppDeps;
  readonly catalog: MessageCatalog;
  /** Boots again in place (the page is not reloaded, so the tab's memory stays). */
  readonly reboot?: () => void;
}): ReactNode {
  const { config, workspace, session } = state;
  const slug = workspace.slug;
  const [loads, setLoads] = useState(state.loads);
  // The data catalog boot read joins the app's before the first page renders (kn-dev spec p2/41 →
  // Copy): the app's copy, such as the approval actions' (kn-dev spec p3/12), is data.
  useState(() => {
    if (state.loads.messages !== null) {
      catalog.replace(state.loads.messages);
    }
    return null;
  });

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

  // Kn-dev spec p10/14 R50: starting or ending an impersonation changes who this tab is, so the
  // shell boots again in place (a page load would lose the token, which lives in this tab's memory
  // only). The same follows an impersonation that ended on its own (`createApiSession`'s 401).
  const acting = loads.principal.impersonation !== undefined;
  useEffect(
    () =>
      subscribeImpersonation(() => {
        if ((currentImpersonation() !== null) !== acting) {
          reboot?.();
        }
      }),
    [acting, reboot],
  );

  const watcher = useMemo(
    () =>
      new ManifestWatcher({
        version: state.loads.version,
        read: (known) => reloadManifest(client, known, state.loads.safeMode),
        apply: (change) => setLoads((current) => ({ ...current, ...change })),
        recheckMs: () => recheckMs(state.loads.settings),
        setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
        clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
        random: Math.random,
      }),
    [client, state.loads],
  );
  useEffect(() => {
    const visible = (): void => {
      if (document.visibilityState === 'visible') {
        void watcher.check();
      }
    };
    watcher.start();
    document.addEventListener('visibilitychange', visible);
    return () => {
      document.removeEventListener('visibilitychange', visible);
      watcher.stop();
    };
  }, [watcher]);

  const issuer = useMemo(
    () =>
      createIssuerClient(config, slug, {
        fetch: deps.fetch,
        timeoutMs: deps.timeoutMs,
        accessToken: () => session.accessToken(),
        actorAccessToken: () => session.actorAccessToken?.() ?? session.accessToken(),
      }),
    [config, slug, deps, session],
  );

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
      issuer,
      apiFor: deps.apiFor,
      localStorage: deps.localStorage,
      navigation: deps.navigation,
      addMessages: catalog.add,
      replaceMessages: catalog.replace,
      messageText: messageResolver(catalog.messages),
      messages: catalog.messages,
      messagesChanged: catalog.subscribe,
      messagesVersion: loads.messagesVersion,
      safeMode: loads.safeMode,
      safeModeAvailable: loads.safeModeAvailable,
      managedByGit: loads.managedByGit,
      home: loads.home,
      moduleRoutes: loads.moduleRoutes,
      manifestDocument: loads.document,
      enterSafeMode: () => deps.navigation.assign(safeModeUrl(true)),
      exitSafeMode: () => {
        forgetSafeMode(deps.sessionStorage);
        deps.navigation.assign(safeModeUrl(false));
      },
      now: deps.now,
      signOut: () => void signOut(config, slug, deps),
      reauthenticate: () => void reauthenticate(config, slug, `${deps.location.pathname}${deps.location.search}`, deps),
      switchAssignment: (assignmentId) =>
        switchAssignment(config, slug, assignmentId, { ...sessionDeps, tokenChanges: tokenFeed }),
      startImpersonation: (request, targetName) => startImpersonation(issuer, request, targetName),
      endImpersonation: () => endImpersonation(issuer),
      refreshMe: async () => {
        const me = await client.get<unknown>('/api/me', { query: { include: 'permissions' } });
        setLoads((current) => ({ ...current, ...readMe(me.data) }));
      },
    }),
    [config, workspace, loads, slug, deps, catalog, sessionDeps, tokenFeed, issuer, client],
  );

  // One loader per workspace: its manifests and modules are kept for the page's life (spec p2/09a).
  const bundles = useMemo<BundleKeys>(() => {
    const loader = createBundleLoader(BUNDLE_MAP, SHARED_MODULES, deps.bundles);
    return { kindOf: (key) => loader.bundleFor(key)?.exposes[key], load: (key) => loader.loadExpose(key) };
  }, [deps.bundles]);

  const routeOptions = useMemo<BuildOptions>(
    () => ({
      registry: PAGE_REGISTRY,
      bundles,
      layouts: { app: <AppChrome />, none: <BareChrome /> },
      root: <ShellRoot />,
      error: <RouteError />,
      shellPath: <ShellPathReload navigation={deps.navigation} />,
    }),
    [deps.navigation, bundles],
  );
  const basename = workspaceRoot(slug) === '' ? '/' : workspaceRoot(slug);
  const built = useRef(shell.routes);
  const router = useMemo(
    () => createBrowserRouter(buildRoutes(built.current, routeOptions), { basename }),
    [routeOptions, basename],
  );
  useEffect(() => {
    if (built.current !== shell.routes) {
      built.current = shell.routes;
      void swapRoutes(router, buildRoutes(shell.routes, routeOptions), shell.routes, basename);
    }
  }, [router, shell.routes, routeOptions, basename]);

  return (
    <ShellProvider value={shell}>
      <ShellApiBridge>
        <ApiProvider client={client}>
          <ThemeProvider slug={slug} theme={loads.theme} settings={loads.settings}>
            <QueryClientProvider client={queryClient}>
              <RealtimeProvider
                slug={slug}
                url={realtimeUrl(deps.origin, slug)}
                enabled={holds(shell.permissions, API_ACCESS) && !acting}
                token={session}
                tokenChanges={tokenFeed.subscribe}
                manifest={watcher}
              >
                <ManifestContext.Provider value={watcher}>
                  <ImpersonationBanner />
                  {shell.safeMode ? <SafeModeBanner /> : null}
                  <RouterProvider router={router} />
                </ManifestContext.Provider>
              </RealtimeProvider>
            </QueryClientProvider>
          </ThemeProvider>
        </ApiProvider>
      </ShellApiBridge>
    </ShellProvider>
  );
}
