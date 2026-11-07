// The shell's status pages (spec p1/11 → Boot, Router, Errors): loading, bootstrap-error,
// workspace-unavailable, a new version, not-found and the unknown-component placeholder.
import { RouteLink } from '@kn/blocks';
import { Button, ErrorMessage, Page, PageHeader, Skeleton, useT, VisuallyHidden } from '@kn/ui';
import { type ReactNode, useEffect, useRef } from 'react';
import type { BootErrorReason } from '../boot/machine.ts';
import { shellPaths } from '../boot/tenant.ts';
import { SafeModeLink } from '../chrome/safeMode.tsx';
import { useShellNavigation } from '../router/navigation.ts';

/** A page outside the router (boot states): the one `main` landmark. */
export function BarePage({ children }: { readonly children: ReactNode }): ReactNode {
  return (
    <main id="main" tabIndex={-1} className="min-h-screen bg-bg text-fg outline-none">
      {children}
    </main>
  );
}

/** A loading state that ends in content or an error (R29). */
export function Loading(): ReactNode {
  const t = useT();
  return (
    <div aria-busy="true" className="mx-auto flex w-full max-w-6xl flex-col gap-4 p-6">
      <VisuallyHidden>{t('ui.loading')}</VisuallyHidden>
      <Skeleton className="h-8 w-48" />
      <Skeleton className="h-32 w-full" />
    </div>
  );
}

export function BootstrapError({
  reason,
  requestId,
  onRetry,
}: {
  readonly reason: BootErrorReason;
  readonly requestId: string | null;
  readonly onRetry: () => void;
}): ReactNode {
  const t = useT();
  return (
    <Page testId="bootstrap-error">
      <PageHeader title={t('boot.error.title')} />
      <ErrorMessage
        testId="bootstrap-error-message"
        title={t(`boot.error.${reason}`)}
        requestId={requestId}
        onRetry={onRetry}
        retryLabel={t('boot.retry')}
      />
    </Page>
  );
}

export function WorkspaceUnavailable(): ReactNode {
  const t = useT();
  const chooser = shellPaths.chooser();
  return (
    <Page testId="workspace-unavailable">
      <PageHeader title={t('boot.workspaceUnavailable')} description={t('shell.workspaceUnavailable.description')} />
      <p>
        <a href={chooser} className="text-primary underline-offset-4 hover:underline">
          {t('boot.workspaceUnavailable.link')}
        </a>
      </p>
    </Page>
  );
}

/** A lazy page failed twice after a rollout (C16): "A new version is available" with Reload. */
export function NewVersion({ onReload }: { readonly onReload: () => void }): ReactNode {
  const t = useT();
  return (
    <Page testId="new-version">
      <PageHeader title={t('boot.newVersion')} />
      <div>
        <Button onClick={onReload}>{t('boot.reload')}</Button>
      </div>
    </Page>
  );
}

export type NotFoundWhat = 'page' | 'record' | 'collection';

/** The not-found page in place (R3; §Errors `404`). */
export function NotFound({ what = 'page' }: { readonly what?: NotFoundWhat }): ReactNode {
  const t = useT();
  const navigation = useShellNavigation();
  return (
    <Page testId="not-found-page">
      <PageHeader
        title={t(`shell.notFound.${what}`)}
        // A page: the address is wrong, or the caller's table has no such route (spec p2/09a C3).
        description={t(what === 'page' ? 'shell.notFound.pageDescription' : 'shell.notFound.description')}
      />
      {navigation.has('core.app.home') ? (
        <p>
          <RouteLink route="core.app.home" className="text-primary underline-offset-4 hover:underline">
            {t('shell.notFound.home')}
          </RouteLink>
        </p>
      ) : null}
      <SafeModeLink />
    </Page>
  );
}

/**
 * A bundle a route needs could not be loaded (spec p2/09a → Router integration; D8): an alert in
 * place of the route, focus on its title, Retry (no reload) and the app home when it exists.
 */
export function BundleUnavailable({ onRetry }: { readonly onRetry: () => void }): ReactNode {
  const t = useT();
  const navigation = useShellNavigation();
  const ref = useRef<HTMLDivElement>(null);
  useEffect(() => {
    ref.current?.querySelector<HTMLElement>('h1')?.focus();
  }, []);
  return (
    <div ref={ref}>
      <Page testId="bundle-unavailable" role="alert">
        <PageHeader title={t('shell.bundle.title')} />
        <div className="flex flex-wrap items-center gap-4">
          <Button testId="bundle-retry" onClick={onRetry}>
            {t('shell.bundle.retry')}
          </Button>
          {navigation.has('core.app.home') ? (
            <RouteLink
              route="core.app.home"
              testId="bundle-home"
              className="text-primary underline-offset-4 hover:underline"
            >
              {t('shell.bundle.home')}
            </RouteLink>
          ) : null}
        </div>
      </Page>
    </div>
  );
}

/** A route whose page component is not in the registry: a visible placeholder, never a blank page. */
export function UnknownComponent({
  componentKey,
  route,
}: {
  readonly componentKey: string;
  readonly route: string;
}): ReactNode {
  const t = useT();
  return (
    <Page testId="unknown-component">
      <PageHeader title={t('shell.unknown.title')} />
      <p className="text-muted-fg text-sm">{t('shell.unknown.detail', { key: componentKey, route })}</p>
    </Page>
  );
}

/** A route row whose `params` this page cannot use. */
export function Misconfigured({ route }: { readonly route: string }): ReactNode {
  const t = useT();
  return (
    <Page testId="misconfigured-page">
      <PageHeader title={t('shell.misconfigured.title')} />
      <ErrorMessage detail={t('shell.misconfigured.detail', { route })} />
    </Page>
  );
}
