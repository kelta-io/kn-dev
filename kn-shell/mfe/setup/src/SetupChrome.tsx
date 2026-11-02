// The setup chrome (`chrome: setup`; spec p1/11 → Setup chrome; spec p2/09a D6): header with the
// mark, the workspace name, "Back to app", the breadcrumb (Setup › page title) and the user menu.
// It records each visit to a setup entry for the hub's recent list (R3).
import { RouteLink } from '@kn/blocks';
import {
  Brand,
  Main,
  SkipLinks,
  UserMenu,
  useLocalStorage,
  useMessages,
  useNavigation,
  useRouteTable,
} from '@kn/shell-api';
import { Breadcrumb, type BreadcrumbItem, Icon, useT } from '@kn/ui';
import { type ReactNode, useEffect } from 'react';
import { SETUP_MESSAGES } from './messages.ts';
import { recordSetupVisit } from './shortcuts.ts';

const SETUP_ROUTE = 'core.setup';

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
      <header className="flex flex-wrap items-center gap-4 border-border border-b bg-surface px-4 py-2">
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
        <div className="min-w-0 flex-1">
          <SetupBreadcrumb />
        </div>
        <UserMenu area="setup" />
      </header>
      <Main />
    </div>
  );
}
