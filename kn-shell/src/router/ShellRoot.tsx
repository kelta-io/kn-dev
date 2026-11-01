// The root of the route tree: what every page gets from the shell (the blocks' navigation,
// permissions, record actions and fallbacks), the route announcer, and the error page of a
// failed lazy page (C16).
import { type BlocksFallbacks, BlocksProvider, type RecordAction } from '@kn/blocks';
import { ErrorMessage, LiveRegion, Page, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { Outlet, useRouteError } from 'react-router';
import { NewVersionError, reloadForNewVersion } from '../boot/chunk.ts';
import { AccessDeniedRoute } from '../pages/AccessDenied.tsx';
import { BarePage, NewVersion, NotFound } from '../pages/status.tsx';
import { useShell } from '../shell/context.tsx';
import { useRouteEffects } from './effects.ts';
import { useShellNavigation } from './navigation.ts';

const FALLBACKS: BlocksFallbacks = { Forbidden: AccessDeniedRoute, NotFound };

export function ShellRoot({
  recordActions,
}: {
  readonly recordActions: Readonly<Record<string, RecordAction>>;
}): ReactNode {
  const { permissions } = useShell();
  const navigation = useShellNavigation();
  const announcement = useRouteEffects();
  return (
    <BlocksProvider
      navigation={navigation}
      permissions={permissions}
      recordActions={recordActions}
      fallbacks={FALLBACKS}
    >
      <Outlet />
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
