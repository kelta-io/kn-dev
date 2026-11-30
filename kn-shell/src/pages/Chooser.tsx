// The workspace chooser (`/`; spec p1/11 → Workspaces, R16, Q2): the remembered workspaces
// (`recent-tenant-<slug>`, a "Signed in" mark, Forget) and a slug field ("Go to workspace"). No
// API call until the user picks a workspace; then the slug check, and only a found one loads.
import { Button, Field, Input, Page, PageHeader, Surface, useT } from '@kn/ui';
import { type FormEvent, type ReactNode, useReducer, useState } from 'react';
import type { PageNavigation } from '../auth/navigation.ts';
import type { ApiFactory } from '../boot/ports.ts';
import { GoStatus, WorkspaceLabel } from '../workspaces/parts.tsx';
import { forgetWorkspace, isSignedIn, listWorkspaces } from '../workspaces/recent.ts';
import { useWorkspaceGo } from '../workspaces/useWorkspaceGo.ts';
import { BarePage } from './status.tsx';

export interface ChooserDeps {
  readonly apiFor: ApiFactory;
  readonly navigation: PageNavigation;
  readonly localStorage: Storage;
  readonly now: () => number;
}

export function Chooser({ deps }: { readonly deps: ChooserDeps }): ReactNode {
  const t = useT();
  const { state, go, reset } = useWorkspaceGo(deps.apiFor, deps.navigation);
  const [slug, setSlug] = useState('');
  // Forget changes storage: render again to read the list anew.
  const [, refresh] = useReducer((n: number) => n + 1, 0);
  const remembered = listWorkspaces(deps.localStorage);
  const now = deps.now();
  const busy = state.kind === 'checking' || state.kind === 'leaving';

  const forget = (target: string): void => {
    forgetWorkspace(deps.localStorage, target);
    reset();
    refresh();
  };
  const submit = (event: FormEvent<HTMLFormElement>): void => {
    event.preventDefault();
    go(slug);
  };

  return (
    <BarePage>
      <Page testId="workspace-chooser" className="max-w-xl">
        <PageHeader title={t('shell.chooser.title')} description={t('shell.chooser.description')} />
        {remembered.length === 0 ? null : (
          <Surface className="flex flex-col gap-1">
            <h2 className="font-semibold text-fg">{t('shell.chooser.recent')}</h2>
            <ul className="flex flex-col gap-1">
              {remembered.map((workspace) => (
                <li key={workspace.slug} className="flex items-center gap-2">
                  <Button
                    variant="ghost"
                    testId={`recent-tenant-${workspace.slug}`}
                    className="h-auto min-w-0 flex-1 justify-start py-2"
                    disabled={busy}
                    onClick={() => go(workspace.slug)}
                  >
                    <WorkspaceLabel
                      workspace={workspace}
                      signedIn={isSignedIn(deps.localStorage, workspace.slug, now)}
                    />
                  </Button>
                  <Button
                    variant="ghost"
                    size="sm"
                    testId={`forget-tenant-${workspace.slug}`}
                    aria-label={t('shell.workspace.forgetNamed', { name: workspace.name })}
                    onClick={() => forget(workspace.slug)}
                  >
                    {t('shell.workspace.forget')}
                  </Button>
                </li>
              ))}
            </ul>
          </Surface>
        )}
        <form noValidate onSubmit={submit} className="flex flex-col gap-3">
          <Field id="chooser-slug" label={t('shell.chooser.slug')} description={t('shell.chooser.slugHint')}>
            {(aria) => (
              <Input
                {...aria}
                testId="workspace-slug-input"
                autoComplete="off"
                autoCapitalize="none"
                spellCheck={false}
                value={slug}
                onChange={(event) => {
                  setSlug(event.target.value);
                  reset();
                }}
              />
            )}
          </Field>
          <div>
            <Button type="submit" testId="workspace-go-button" disabled={busy || slug.trim() === ''}>
              {t('shell.chooser.go')}
            </Button>
          </div>
        </form>
        <GoStatus
          state={state}
          remembered={state.kind === 'not-found' && remembered.some((w) => w.slug === state.slug)}
          onForget={forget}
        />
      </Page>
    </BarePage>
  );
}
