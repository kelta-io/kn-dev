// The setup chrome (`chrome: setup`; spec p1/11 → Setup chrome): header with the mark, the
// workspace name, "Back to app", the breadcrumb (Setup › page title) and the user menu.
import { RouteLink } from '@kn/blocks';
import { Breadcrumb, type BreadcrumbItem, Icon, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useCurrentRow, useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { Brand, Main, SkipLinks } from './parts.tsx';
import { UserMenu } from './UserMenu.tsx';

const SETUP_ROUTE = 'core.setup';

function SetupBreadcrumb(): ReactNode {
  const t = useT();
  const { routes } = useShell();
  const navigation = useShellNavigation();
  const row = useCurrentRow();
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

export function SetupChrome(): ReactNode {
  const t = useT();
  const navigation = useShellNavigation();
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
