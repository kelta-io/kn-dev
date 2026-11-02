// The end-user chrome (`chrome: app`; spec p1/11 → End-user shell, R28): header with the mark,
// the workspace name, the object navigation and the user menu. Phase 1's navigation lists the
// active, non-system collections the user may read, as links to `core.app.records`; Phase 2's
// menus replace it and keep it as the default.
import { RouteLink } from '@kn/blocks';
import { cn, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useParams } from 'react-router';
import { useCurrentRow, useShellNavigation } from '../router/navigation.ts';
import { useCollections } from '../shell/collections.ts';
import { useShell } from '../shell/context.tsx';
import { Brand, Main, SkipLinks } from './parts.tsx';
import { UserMenu } from './UserMenu.tsx';

const RECORDS_ROUTE = 'core.app.records';

function ObjectNavigation(): ReactNode {
  const t = useT();
  const { permissions } = useShell();
  const navigation = useShellNavigation();
  const collections = useCollections('app');
  const current = useCurrentRow()?.name;
  const params = useParams();
  const shown = navigation.has(RECORDS_ROUTE)
    ? (collections.data ?? []).filter((c) => permissions.objectPermissions[c.name]?.canRead !== false)
    : [];
  return (
    <nav id="main-navigation" aria-label={t('shell.nav.objects')} className="min-w-0 flex-1">
      <ul className="flex gap-1 overflow-x-auto">
        {shown.map((collection) => {
          const active = current === RECORDS_ROUTE && params.collection === collection.name;
          return (
            <li key={collection.id}>
              <RouteLink
                route={RECORDS_ROUTE}
                params={{ collection: collection.name }}
                {...(active ? { 'aria-current': 'page' as const } : {})}
                className={cn(
                  'block whitespace-nowrap rounded-md px-3 py-1.5 text-sm hover:bg-accent',
                  active ? 'bg-primary/10 font-medium text-primary' : 'text-muted-fg',
                )}
              >
                {collection.displayName}
              </RouteLink>
            </li>
          );
        })}
      </ul>
    </nav>
  );
}

export function AppChrome(): ReactNode {
  return (
    <div className="flex min-h-screen flex-col bg-bg text-fg">
      <SkipLinks navigation />
      <header className="sticky top-0 z-20 flex min-h-12 items-center gap-3 border-border border-b bg-surface px-3 py-2 sm:px-4">
        <Brand />
        <ObjectNavigation />
        <UserMenu area="app" />
      </header>
      <Main />
    </div>
  );
}
