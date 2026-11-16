// The user menu's workspace switcher (spec p1/11 → Workspaces; R14, R15): the other remembered
// workspaces (`switch-workspace-<slug>`, never the current one) with a "Signed in" mark for a
// live session, and "All workspaces" (`/`). Choosing one runs the slug check first.
import { Button, Dialog, useT } from '@kn/ui';
import { type ReactNode, useReducer } from 'react';
import { shellPaths } from '../boot/tenant.ts';
import { useShell } from '../shell/context.tsx';
import { GoStatus, WorkspaceLabel } from '../workspaces/parts.tsx';
import { forgetWorkspace, isSignedIn, listWorkspaces } from '../workspaces/recent.ts';
import { useWorkspaceGo } from '../workspaces/useWorkspaceGo.ts';

export function WorkspaceSwitcher({
  open,
  onOpenChange,
}: {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
}): ReactNode {
  const t = useT();
  const shell = useShell();
  const { state, go, reset } = useWorkspaceGo(shell.apiFor, shell.navigation);
  // Forget changes storage: render again to read the list anew.
  const [, refresh] = useReducer((n: number) => n + 1, 0);
  const others = listWorkspaces(shell.localStorage).filter((w) => w.slug !== shell.workspace.slug);
  const now = shell.now();
  return (
    <Dialog
      open={open}
      onOpenChange={(next) => {
        reset();
        onOpenChange(next);
      }}
      title={t('shell.switcher.title')}
      testId="workspace-switcher"
    >
      {others.length === 0 ? (
        <p className="text-muted-fg text-sm">{t('shell.switcher.none')}</p>
      ) : (
        <ul className="flex flex-col gap-1">
          {others.map((workspace) => (
            <li key={workspace.slug}>
              <Button
                variant="ghost"
                testId={`switch-workspace-${workspace.slug}`}
                className="h-auto w-full justify-start py-2"
                onClick={() => go(workspace.slug)}
              >
                <WorkspaceLabel workspace={workspace} signedIn={isSignedIn(shell.localStorage, workspace.slug, now)} />
              </Button>
            </li>
          ))}
        </ul>
      )}
      <GoStatus
        state={state}
        remembered={state.kind === 'not-found' && others.some((w) => w.slug === state.slug)}
        onForget={(slug) => {
          forgetWorkspace(shell.localStorage, slug);
          reset();
          refresh();
        }}
      />
      <div>
        <Button
          variant="secondary"
          testId="all-workspaces-menu-item"
          onClick={() => shell.navigation.assign(shellPaths.chooser())}
        >
          {t('shell.switcher.all')}
        </Button>
      </div>
    </Dialog>
  );
}
