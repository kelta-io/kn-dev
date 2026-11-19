// A signed-in workspace (boot step 7, Ready): the session upkeep, the workspace's API client and
// QueryClient, what every page reads from the shell, the theme (kn-dev spec p2/23), and the router
// built from its `ui-routes` under the basename `/{slug}`. The router is created once: a changed manifest swaps its routes in
// place (spec p2/33 R29).
import { createApiClient } from '@kn/sdk';
import { ApiProvider } from '@kn/sdk/react';
import { QueryClientProvider } from '@tanstack/react-query';
import { type ReactNode, useEffect, useMemo, useRef, useState } from 'react';
import { createBrowserRouter } from 'react-router';
import { RouterProvider } from 'react-router/dom';
import { createIssuerClient } from '../auth/issuerClient.ts';
import { reauthenticate } from '../auth/login.ts';
import { signOut } from '../auth/logout.ts';
import type { PageNavigation } from '../auth/navigation.ts';
import { peekSession, sessionEmail } from '../auth/storage.ts';
import { createTokenChanges } from '../auth/tokenChanges.ts';
import { type SignedInSessionDeps, useSignedInSession } from '../auth/useSignedInSession.ts';
import { BUNDLE_MAP, SHARED_MODULES } from '../boot/bundleMap.ts';
import { createBundleLoader, createModuleLoader } from '../boot/bundles.ts';
import { createIsolatedRefs, partitionRefs } from '../boot/isolated/refs.ts';
import { reloadManifest } from '../boot/loads.ts';
import type { BootState } from '../boot/machine.ts';
import { MODULE_SURFACE } from '../boot/moduleSurface.ts';
import { forgetSafeMode, withSafeModeParam } from '../boot/safeMode.ts';
import { AppChrome } from '../chrome/AppChrome.tsx';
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
import { SHELL_RECORD_ACTIONS } from '../router/shellActions.ts';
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
}: {
  readonly state: ReadyState;
  readonly deps: AppDeps;
  readonly catalog: MessageCatalog;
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

  // The module loader (kn-dev spec p4/08 C9): one per workspace, its refs replaced at each re-read
  // of the manifest, before the new loads render. L4's first-party keys: the shell's registry, its
  // own record actions and the first-party bundles' exposes (the compiled view table is `kn.*`, which
  // L1 and L3 already keep from any module).
  const [modules] = useState(() => {
    const firstParty = new Set([
      ...Object.keys(PAGE_REGISTRY),
      ...Object.keys(SHELL_RECORD_ACTIONS),
      ...BUNDLE_MAP.flatMap((bundle) => Object.keys(bundle.exposes)),
    ]);
    const loader = createModuleLoader(MODULE_SURFACE, firstParty, deps.bundles);
    // The isolated refs (kn-dev spec p4/14 C10): IL6 takes a module id named by both members, or
    // twice, out of both before either reads its list.
    const isolated = createIsolatedRefs({
      origin: deps.origin,
      issuerOrigin: new URL(config.issuerBase).origin,
      slug,
      firstParty,
    });
    const apply = (moduleBundles: readonly unknown[], isolatedModules: readonly unknown[]): void => {
      loader.setRefs(partitionRefs(moduleBundles, isolatedModules).moduleBundles);
      isolated.setRefs(isolatedModules, moduleBundles);
    };
    apply(state.loads.moduleBundles, state.loads.isolatedModules);
    return { loader, isolated, apply };
  });

  const watcher = useMemo(
    () =>
      new ManifestWatcher({
        version: state.loads.version,
        read: (known) => reloadManifest(client, known, state.loads.safeMode),
        apply: (change) => {
          modules.apply(change.moduleBundles, change.isolatedModules);
          setLoads((current) => ({ ...current, ...change }));
        },
        recheckMs: () => recheckMs(state.loads.settings),
        setTimeout: (callback, ms) => globalThis.setTimeout(callback, ms),
        clearTimeout: (handle) => globalThis.clearTimeout(handle as ReturnType<typeof setTimeout>),
        random: Math.random,
      }),
    [client, state.loads, modules],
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
      addMessages: catalog.add,
      replaceMessages: catalog.replace,
      messageText: messageResolver(catalog.messages),
      messagesVersion: loads.messagesVersion,
      safeMode: loads.safeMode,
      safeModeAvailable: loads.safeModeAvailable,
      managedByGit: loads.managedByGit,
      home: loads.home,
      moduleRoutes: loads.moduleRoutes,
      enterSafeMode: () => deps.navigation.assign(safeModeUrl(true)),
      exitSafeMode: () => {
        forgetSafeMode(deps.sessionStorage);
        deps.navigation.assign(safeModeUrl(false));
      },
      now: deps.now,
      signOut: () => void signOut(config, slug, deps),
      reauthenticate: () => void reauthenticate(config, slug, `${deps.location.pathname}${deps.location.search}`, deps),
      modules: {
        loader: modules.loader,
        isolated: modules.isolated,
        recheck: watcher.recheck,
        reload: deps.bundles.reload,
      },
    }),
    [config, workspace, loads, slug, deps, session, catalog, modules, watcher],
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
  const basename = `/${encodeURIComponent(slug)}`;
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
                enabled={holds(shell.permissions, API_ACCESS)}
                token={session}
                tokenChanges={tokenFeed.subscribe}
                manifest={watcher}
              >
                <ManifestContext.Provider value={watcher}>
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
