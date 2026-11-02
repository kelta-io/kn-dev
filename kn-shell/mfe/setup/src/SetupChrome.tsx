// The setup chrome (`chrome: setup`; spec p1/11 → Setup chrome; spec p2/09a D6): header with the
// mark, the workspace name, "Back to app", the breadcrumb (Setup › page title) and the user menu.
// It records each visit to a setup entry for the hub's recent list (R3).
import { RouteLink } from '@kn/blocks';
import {
  Brand,
  byOrderThenName,
  Main,
  mayOpen,
  SkipLinks,
  UserMenu,
  useLocalStorage,
  useMessages,
  useNavigation,
  usePermissions,
  useRouteTable,
} from '@kn/shell-api';
import { Breadcrumb, type BreadcrumbItem, cn, Icon, useT } from '@kn/ui';
import { type ReactNode, useEffect } from 'react';
import { SETUP_MESSAGES } from './messages.ts';
import { recordSetupVisit } from './shortcuts.ts';

const SETUP_ROUTE = 'core.setup';

/** Navigation uses the same category and permission data as the setup hub. */
function SetupNavigation(): ReactNode {
  const t = useT();
  const { rows, setupCategories, current } = useRouteTable();
  const permissions = usePermissions();
  const navigation = useNavigation();
  return (
    <aside className="hidden w-56 shrink-0 border-border border-r bg-surface lg:block">
      <nav
        aria-label={t('shell.setup.title')}
        className="sticky top-12 flex max-h-[calc(100vh-3rem)] flex-col gap-4 overflow-y-auto p-2"
      >
        {navigation.has(SETUP_ROUTE) ? (
          <RouteLink
            route={SETUP_ROUTE}
            aria-current={current?.name === SETUP_ROUTE ? 'page' : undefined}
            className={cn(
              'flex items-center gap-2 rounded-sm px-2.5 py-1.5 font-medium text-sm transition-colors hover:bg-muted',
              current?.name === SETUP_ROUTE ? 'bg-primary/10 text-primary' : 'text-muted-fg',
            )}
          >
            <Icon name="layout-grid" />
            {t('shell.setup.title')}
          </RouteLink>
        ) : null}
        {[...setupCategories].sort(byOrderThenName).map((category) => {
          const entries = rows
            .filter(
              (row) =>
                row.enabled && row.setupCategory === category.name && mayOpen(row, permissions.systemPermissions),
            )
            .sort(byOrderThenName);
          return entries.length === 0 ? null : (
            <div key={category.name} className="flex flex-col gap-1">
              <p className="px-2.5 font-medium text-muted-fg text-xs tracking-wide">{category.displayName}</p>
              <ul className="flex flex-col gap-1">
                {entries.map((row) => (
                  <li key={row.name}>
                    <RouteLink
                      route={row.name}
                      aria-current={current?.name === row.name ? 'page' : undefined}
                      className={cn(
                        'flex items-center gap-2 rounded-sm px-2.5 py-1.5 text-sm transition-colors hover:bg-muted',
                        current?.name === row.name
                          ? 'bg-primary/10 font-medium text-primary'
                          : 'text-muted-fg hover:text-fg',
                      )}
                    >
                      <Icon name={row.icon} className="shrink-0" />
                      <span className="truncate">{row.title ?? row.name}</span>
                    </RouteLink>
                  </li>
                ))}
              </ul>
            </div>
          );
        })}
      </nav>
    </aside>
  );
}

function SetupBreadcrumb(): ReactNode {
  const t = useT();
  const routes = useRouteTable();
  const navigation = useNavigation();
  const row = routes.current;
  const setupTitle = routes.get(SETUP_ROUTE)?.title ?? t('shell.setup.title');
  const items: BreadcrumbItem[] =
    row === undefined || row.name === SETUP_ROUTE
      ? [{ label: setupTitle }]
      : [
          ...(navigation.has(SETUP_ROUTE)
            ? [
                {
                  label: setupTitle,
                  href: navigation.href(SETUP_ROUTE),
                  onNavigate: () => navigation.navigate(SETUP_ROUTE),
                },
              ]
            : []),
          { label: row.title ?? row.name },
        ];
  return <Breadcrumb items={items} />;
}

/** Moves the current setup entry (a row with a `setupCategory`) to the front of the recent list. */
function useRecordVisit(): void {
  const storage = useLocalStorage();
  const row = useRouteTable().current;
  const name = row !== undefined && row.setupCategory !== null ? row.name : null;
  useEffect(() => {
    if (name !== null) {
      recordSetupVisit(storage, name);
    }
  }, [name, storage]);
}

export function SetupChrome(): ReactNode {
  useMessages(SETUP_MESSAGES);
  useRecordVisit();
  const t = useT();
  const navigation = useNavigation();
  return (
    <div className="flex min-h-screen flex-col bg-bg text-fg">
      <SkipLinks navigation={false} />
      <header className="sticky top-0 z-20 flex min-h-12 flex-wrap items-center gap-3 border-border border-b bg-surface px-3 py-2 sm:gap-4 sm:px-4">
        <Brand />
        {navigation.has('core.app.home') ? (
          <RouteLink
            route="core.app.home"
            className="flex items-center gap-1 rounded-md px-2 py-1 text-muted-fg text-sm hover:bg-accent hover:text-fg"
          >
            <Icon name="arrow-left" />
            {t('shell.menu.backToApp')}
          </RouteLink>
        ) : null}
        <div className="min-w-0 flex-1 border-border border-l pl-4">
          <SetupBreadcrumb />
        </div>
        <UserMenu area="setup" />
      </header>
      <div className="flex min-w-0 flex-1">
        <SetupNavigation />
        <Main />
      </div>
    </div>
  );
}
