// Pieces every chrome shares (spec p1/11 → Accessibility, End-user shell, Setup chrome): the skip
// links, the brand (the theme's logo or the product mark, with the brand name; kn-dev spec p2/23
// R11, p9/08 R13), and the `main` landmark.
import { RouteLink } from '@kn/blocks';
import { useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { Outlet } from 'react-router';
import markUrl from '../assets/mark.svg';
import { useHomeRoute } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';
import { useTheme } from '../theme/provider.tsx';
import { useFrame } from './framePlace.ts';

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

/**
 * The name the brand shows (kn-dev spec p9/08 R13): the effective `ui.brand.name` at the caller's
 * node, else the workspace name.
 */
function useBrandName(): string {
  const { workspace, settings } = useShell();
  const name = settings['ui.brand.name'];
  return typeof name === 'string' && name.trim() !== '' ? name : workspace.name;
}

/**
 * The theme's logo for the resolved mode, named by the brand name; the product mark when the theme
 * has none or the logo fails to load (an origin outside `edge.image-origins` is blocked by the CSP).
 */
function BrandImage(): ReactNode {
  const t = useT();
  const name = useBrandName();
  const { theme, resolved } = useTheme();
  const logo = theme?.logo == null ? null : theme.logo[resolved];
  // The URL that failed: another URL (a mode or theme change) gets its own try.
  const [failed, setFailed] = useState<string | null>(null);
  if (logo === null || failed === logo) {
    return <img src={markUrl} alt={t('app.name')} data-testid="brand-mark" className="size-6 rounded-sm" />;
  }
  return (
    <img
      src={logo}
      alt={name}
      data-testid="brand-logo"
      referrerPolicy="no-referrer"
      className="h-6 w-auto max-w-32 object-contain"
      onError={() => setFailed(logo)}
    />
  );
}

/** The brand and the brand name, linking to the caller's home when there is one (kn-dev spec p8/35 R3). */
export function Brand(): ReactNode {
  const name = useBrandName();
  const home = useHomeRoute();
  const frame = useFrame();
  if (frame?.covered === true) {
    return null;
  }
  const content = (
    <>
      <BrandImage />
      <span
        className={
          frame?.place === 'rail' ? 'sr-only' : 'max-w-40 truncate font-semibold text-fg text-sm tracking-tight'
        }
      >
        {name}
      </span>
    </>
  );
  return home === null ? (
    <span className="kn-brand">{content}</span>
  ) : (
    <RouteLink route={home} className="kn-brand">
      {content}
    </RouteLink>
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
