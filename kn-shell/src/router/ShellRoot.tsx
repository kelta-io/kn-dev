// The root of the route tree: what every page gets from the shell (the blocks' navigation,
// permissions, record actions, fallbacks, the signed-in user and the realtime registry; the menus'
// count slots, the frame's state), the route announcer, and the error page of a failed lazy page (C16).
import { type BlocksDensity, type BlocksFallbacks, BlocksProvider, type RecordAction, webFiles } from '@kn/blocks';
import { ErrorMessage, LiveRegion, Page, useT } from '@kn/ui';
import { type ReactNode, useEffect, useMemo, useState } from 'react';
import { Outlet, useRouteError } from 'react-router';
import { NewVersionError, reloadForNewVersion } from '../boot/chunk.ts';
import { FrameStateProvider } from '../chrome/frameState.tsx';
import { MenuCountContext, MenuCountSlots, maxMenuCounts } from '../chrome/MenuCount.tsx';
import { useWorkHere } from '../org/workHere.tsx';
import { AccessDeniedRoute } from '../pages/AccessDenied.tsx';
import { BarePage, NewVersion, NotFound } from '../pages/status.tsx';
import { useRealtimeRegistry } from '../realtime/provider.tsx';
import { useShell } from '../shell/context.tsx';
import { useTheme } from '../theme/provider.tsx';
import { CoreRuntimeProvider, deviceZone } from '../views/CoreRuntimeProvider.tsx';
import { shellEditing } from './editing.tsx';
import { useRouteEffects } from './effects.ts';
import { useManifestWatcher } from './manifest.ts';
import { useCurrentRow, useShellNavigation } from './navigation.ts';
import { SHELL_RECORD_ACTIONS } from './shellActions.ts';

const FALLBACKS: BlocksFallbacks = { Forbidden: AccessDeniedRoute, NotFound };

/** The shell's own record actions by default; a bundle's come with the route that names them (spec p2/09a). */
export function ShellRoot({
  recordActions = SHELL_RECORD_ACTIONS,
}: {
  readonly recordActions?: Readonly<Record<string, RecordAction>>;
}): ReactNode {
  const { permissions, settings, principal, moduleRoutes, workspace } = useShell();
  // "Work here" reads the caller's assignments to decide where it shows (kn-dev spec p9/13 R19).
  const actions = useWorkHere(recordActions);
  const realtime = useRealtimeRegistry();
  // One allocation of count badges across the menus on screen (kn-dev spec p3/12 C10).
  const [countSlots] = useState(() => new MenuCountSlots(maxMenuCounts(settings)));
  useEffect(() => countSlots.setMax(maxMenuCounts(settings)), [countSlots, settings]);
  const navigation = useShellNavigation();
  const announcement = useRouteEffects();
  // The setup host re-reads the manifest on the timer even with a healthy socket (spec p2/33 R27).
  const watcher = useManifestWatcher();
  const setupHost = useCurrentRow()?.area === 'setup';
  // The user's density, offered to a list beside its columns (kn-dev spec ops/ui-ledger R25): a
  // choice applies at once and is written as the user's own `ui.density`, as the user menu's is.
  const { density: densityValue, chooseDensity } = useTheme();
  const density = useMemo<BlocksDensity>(
    () => ({ value: densityValue, choose: chooseDensity }),
    [densityValue, chooseDensity],
  );
  const zone = principal.timeZone ?? deviceZone();
  const editing = useMemo(() => shellEditing(workspace.slug, window.sessionStorage, zone), [workspace.slug, zone]);
  useEffect(() => watcher?.setupHost(setupHost), [watcher, setupHost]);
  return (
    <BlocksProvider
      navigation={navigation}
      permissions={permissions}
      recordActions={actions}
      fallbacks={FALLBACKS}
      settings={settings}
      userId={principal.userId}
      orgNodeId={principal.bindingNodeId}
      realtime={realtime}
      moduleRoutes={moduleRoutes}
      files={webFiles}
      density={density}
      editing={editing}
    >
      <CoreRuntimeProvider>
        <MenuCountContext.Provider value={countSlots}>
          <FrameStateProvider>
            <Outlet />
          </FrameStateProvider>
        </MenuCountContext.Provider>
      </CoreRuntimeProvider>
      <LiveRegion message={announcement} testId="route-announcer" />
    </BlocksProvider>
  );
}

/** A route that threw: "A new version is available" after a failed lazy page, else an error panel. */
export function RouteError(): ReactNode {
  const t = useT();
  const error = useRouteError();
  return (
    <BarePage>
      {error instanceof NewVersionError ? (
        <NewVersion onReload={() => reloadForNewVersion()} />
      ) : (
        <Page>
          <ErrorMessage title={t('shell.error.title')} detail={error instanceof Error ? error.message : null} />
        </Page>
      )}
    </BarePage>
  );
}
