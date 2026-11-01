// The app (spec p1/11 → Boot): the boot state machine's state, rendered. Messages, toasts and a
// polite live region sit above every state; the static start-up notice goes once React renders.
import { I18nProvider, LiveRegion, Toaster, useT } from '@kn/ui';
import { type ReactNode, useEffect } from 'react';
import { signOut } from '../auth/logout.ts';
import { shellPaths } from '../boot/tenant.ts';
import { useBoot } from '../boot/useBoot.ts';
import { MESSAGES } from '../i18n/messages.ts';
import { AccessDenied } from '../pages/AccessDenied.tsx';
import { Chooser } from '../pages/Chooser.tsx';
import { LoginPage } from '../pages/LoginPage.tsx';
import { BarePage, BootstrapError, Loading, WorkspaceUnavailable } from '../pages/status.tsx';
import type { AppDeps } from './deps.ts';
import { Workspace } from './Workspace.tsx';

function BootView({ deps }: { readonly deps: AppDeps }): ReactNode {
  const t = useT();
  const { state, retry } = useBoot(deps);
  let view: ReactNode;
  switch (state.kind) {
    case 'loading':
    case 'redirecting':
      view = (
        <BarePage>
          <Loading />
        </BarePage>
      );
      break;
    case 'chooser':
      view = <Chooser deps={deps} />;
      break;
    case 'login':
      view = <LoginPage config={state.config} workspace={state.workspace} search={deps.location.search} deps={deps} />;
      break;
    case 'workspace-unavailable':
      view = (
        <BarePage>
          <WorkspaceUnavailable />
        </BarePage>
      );
      break;
    case 'bootstrap-error':
      view = (
        <BarePage>
          <BootstrapError reason={state.reason} requestId={state.requestId} onRetry={retry} />
        </BarePage>
      );
      break;
    case 'access-denied':
      view = (
        <BarePage>
          <AccessDenied
            email={state.email}
            onDashboard={() => deps.navigation.assign(shellPaths.app(state.workspace.slug))}
            onBack={() => window.history.back()}
            onSignOut={() => void signOut(state.config, state.workspace.slug, deps)}
          />
        </BarePage>
      );
      break;
    case 'ready':
      view = <Workspace state={state} deps={deps} />;
      break;
  }
  return (
    <>
      {view}
      <LiveRegion message={state.kind === 'loading' ? t('ui.loading') : ''} testId="boot-announcer" />
    </>
  );
}

export function App({ deps }: { readonly deps: AppDeps }): ReactNode {
  useEffect(() => {
    deps.document.getElementById('kn-start-notice')?.remove();
  }, [deps]);
  return (
    <I18nProvider messages={MESSAGES}>
      <BootView deps={deps} />
      <Toaster />
    </I18nProvider>
  );
}
