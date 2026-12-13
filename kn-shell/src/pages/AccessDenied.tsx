// The access-denied page (`shell.access-denied`; spec p1/11 R4, C6): "Access Denied", who is
// signed in, "Go to Dashboard" (the `core.root` route), "Go Back" (history back) and Sign out.
// The boot 403 page uses the same body without the router or the app chrome; when the edge
// refused the sign-in's binding it also offers "Choose where to work" (kn-dev spec p9/02 C16).
import { Button, Page, PageHeader, Stack, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useNavigate } from 'react-router';
import { shellPaths } from '../boot/tenant.ts';
import { useShellNavigation } from '../router/navigation.ts';
import { useShell } from '../shell/context.tsx';

export interface AccessDeniedProps {
  readonly email: string | null;
  readonly onDashboard: () => void;
  readonly onBack: () => void;
  readonly onSignOut: () => void;
  /** A sign-in with `prompt=select_account`; shown only when given. */
  readonly onChooseWhere?: () => void;
}

export function AccessDenied({ email, onDashboard, onBack, onSignOut, onChooseWhere }: AccessDeniedProps): ReactNode {
  const t = useT();
  return (
    <Page testId="unauthorized-page">
      <PageHeader title={t('shell.denied.title')} description={t('shell.denied.description')} />
      {email === null ? null : <p className="text-sm">{t('auth.loggedInAs', { email })}</p>}
      <Stack direction="row" gap={2}>
        {onChooseWhere === undefined ? null : (
          <Button onClick={onChooseWhere} testId="choose-where-to-work">
            {t('shell.denied.chooseWhere')}
          </Button>
        )}
        <Button onClick={onDashboard}>{t('shell.denied.dashboard')}</Button>
        <Button variant="secondary" onClick={onBack}>
          {t('shell.denied.back')}
        </Button>
        <Button variant="ghost" onClick={onSignOut}>
          {t('auth.signOut')}
        </Button>
      </Stack>
    </Page>
  );
}

/** In the router: the `shell.access-denied` route, a route the caller may not open, a 403 in place. */
export function AccessDeniedRoute(): ReactNode {
  const shell = useShell();
  const navigation = useShellNavigation();
  const navigate = useNavigate();
  return (
    <AccessDenied
      email={shell.email}
      onDashboard={() =>
        navigation.has('core.root')
          ? navigation.navigate('core.root')
          : shell.navigation.assign(shellPaths.app(shell.workspace.slug))
      }
      onBack={() => void navigate(-1)}
      onSignOut={shell.signOut}
    />
  );
}
