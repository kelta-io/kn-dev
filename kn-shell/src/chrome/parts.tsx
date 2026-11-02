// Pieces every chrome shares (spec p1/11 → Accessibility, End-user shell, Setup chrome): the skip
// links, the product mark with the workspace name, and the `main` landmark.
import { RouteLink } from '@kn/blocks';
import { useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { Outlet } from 'react-router';
import markUrl from '../assets/mark.svg';
import { useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';

const skipLink =
  'sr-only focus:not-sr-only focus:fixed focus:top-2 focus:left-2 focus:z-50 focus:rounded-md focus:bg-bg focus:px-3 focus:py-2 focus:text-fg focus:shadow-md';

/**
 * The first focusable elements of the page: "Skip to content" and, in the app, "Skip to
 * navigation". Plain fragment links: the browser focuses the landmark (`tabIndex={-1}`), and the
 * router's focus move ignores a change of the hash alone.
 */
export function SkipLinks({ navigation }: { readonly navigation: boolean }): ReactNode {
  const t = useT();
  return (
    <div>
      <a href="#main" className={skipLink}>
        {t('shell.skip.content')}
      </a>
      {navigation ? (
        <a href="#main-navigation" className={skipLink}>
          {t('shell.skip.navigation')}
        </a>
      ) : null}
    </div>
  );
}

/** The product mark and the workspace name, linking to the app home when it exists. */
export function Brand(): ReactNode {
  const t = useT();
  const { workspace } = useShell();
  const navigation = useShellNavigation();
  const content = (
    <>
      <img src={markUrl} alt={t('app.name')} className="size-6 rounded-sm" />
      <span className="max-w-40 truncate font-semibold text-fg text-sm tracking-tight">{workspace.name}</span>
    </>
  );
  return navigation.has('core.app.home') ? (
    <RouteLink route="core.app.home" className="flex items-center gap-2 rounded-md">
      {content}
    </RouteLink>
  ) : (
    <span className="flex items-center gap-2">{content}</span>
  );
}

/** The page's `main` landmark (`id="main"`), the target of "Skip to content". */
export function Main(): ReactNode {
  return (
    <main id="main" tabIndex={-1} className="min-w-0 flex-1 outline-none">
      <Outlet />
    </main>
  );
}

/** The `none` chrome's frame around any content: a bundle's chrome loading or failing renders here. */
export function BareChromeFrame({ children }: { readonly children: ReactNode }): ReactNode {
  return (
    <div className="flex min-h-screen flex-col bg-bg text-fg">
      <SkipLinks navigation={false} />
      <main id="main" tabIndex={-1} className="flex-1 outline-none">
        {children}
      </main>
    </div>
  );
}

/** `chrome: none`: the page alone, with its skip link. */
export function BareChrome(): ReactNode {
  return (
    <BareChromeFrame>
      <Outlet />
    </BareChromeFrame>
  );
}
