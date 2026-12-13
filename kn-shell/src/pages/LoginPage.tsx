// The login page (`/{slug}/login`; spec p1/11 → Sign-in, R6, R7, C12): one Sign in button, no
// form. It starts sign-in at once unless signed out or showing an error; an error code shows its
// fixed message, never `error_description`. A discovery failure is bootstrap-error with Retry, or
// "Workspace not available" for an unknown tenant. A user with no live assignment (kn-dev spec
// p9/02 §5 Q1) gets its message and Sign out instead of Sign in.
import { Button, ErrorMessage, Page, PageHeader, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import markUrl from '../assets/mark.svg';
import type { SignInDeps } from '../auth/login.ts';
import { type SignOutDeps, signOut } from '../auth/logout.ts';
import type { IssuerFailure } from '../auth/oidc.ts';
import { useLoginPage } from '../auth/useLoginPage.ts';
import type { ShellConfig } from '../boot/config.ts';
import type { BootErrorReason, Workspace } from '../boot/machine.ts';
import { BarePage, BootstrapError, Loading, WorkspaceUnavailable } from './status.tsx';

const FAILURE_REASONS: Readonly<Record<Exclude<IssuerFailure, 'tenant-not-found'>, BootErrorReason>> = {
  network: 'network',
  timeout: 'network',
  busy: 'busy',
  csp: 'csp',
  protocol: 'unexpected',
};

export function LoginPage({
  config,
  workspace,
  search,
  deps,
}: {
  readonly config: ShellConfig;
  readonly workspace: Workspace;
  readonly search: string;
  /** Stable (memoized): the page's sign-in callbacks depend on it. */
  readonly deps: SignInDeps & SignOutDeps;
}): ReactNode {
  const t = useT();
  const { state, signIn, retry } = useLoginPage(config, workspace.slug, search, deps);

  if (state.kind === 'failed') {
    return (
      <BarePage>
        {state.failure === 'tenant-not-found' ? (
          <WorkspaceUnavailable />
        ) : (
          <BootstrapError reason={FAILURE_REASONS[state.failure]} requestId={null} onRetry={retry} />
        )}
      </BarePage>
    );
  }
  if (state.kind === 'starting') {
    return (
      <BarePage>
        <Loading />
      </BarePage>
    );
  }
  return (
    <BarePage>
      <Page testId="login-page" className="max-w-md">
        <img src={markUrl} alt={t('app.name')} className="size-10" />
        <PageHeader title={t('shell.login.title', { workspace: workspace.name })} />
        {state.kind === 'error' || state.kind === 'no-assignment' ? <ErrorMessage title={t(state.messageKey)} /> : null}
        {state.kind === 'refused' ? <ErrorMessage title={t('auth.sessionNotStarted')} /> : null}
        {state.kind === 'signed-out' ? <p className="text-muted-fg text-sm">{t('auth.signedOut')}</p> : null}
        <div>
          {state.kind === 'no-assignment' ? (
            <Button onClick={() => void signOut(config, workspace.slug, deps)} testId="sign-out-button">
              {t('auth.signOut')}
            </Button>
          ) : (
            <Button onClick={signIn} testId="sign-in-button">
              {t('auth.signIn')}
            </Button>
          )}
        </div>
      </Page>
    </BarePage>
  );
}
