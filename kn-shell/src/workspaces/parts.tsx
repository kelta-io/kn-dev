// The chooser's and the switcher's shared parts (spec p1/11 → Workspaces): one remembered
// workspace, and what the slug check answered.
import { Button, Icon, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import type { RememberedWorkspace } from './recent.ts';
import type { GoState } from './useWorkspaceGo.ts';

/** A remembered workspace's name, slug and, with a live session, the "Signed in" mark. */
export function WorkspaceLabel({
  workspace,
  signedIn,
}: {
  readonly workspace: RememberedWorkspace;
  readonly signedIn: boolean;
}): ReactNode {
  const t = useT();
  const users = workspace.users.map((user) => user.email).join(', ');
  return (
    <span className="flex min-w-0 flex-1 items-center gap-3 text-left">
      <Icon name="building" className="text-muted-fg" />
      <span className="flex min-w-0 flex-col">
        <span className="truncate font-medium text-fg">{workspace.name}</span>
        <span className="truncate text-muted-fg text-xs">
          {users === '' ? workspace.slug : t('shell.workspace.slugAndUsers', { slug: workspace.slug, users })}
        </span>
      </span>
      {signedIn ? <Icon name="circle" label={t('shell.workspace.signedIn')} className="size-3 text-success" /> : null}
    </span>
  );
}

/** "Workspace not found" (with Forget when remembered), "Try again", or the slug rule. */
export function GoStatus({
  state,
  remembered,
  onForget,
}: {
  readonly state: GoState;
  readonly remembered: boolean;
  readonly onForget: (slug: string) => void;
}): ReactNode {
  const t = useT();
  switch (state.kind) {
    case 'not-found':
      return (
        <div data-testid="workspace-not-found" role="alert" className="flex flex-wrap items-center gap-2 text-sm">
          <Icon name="circle-alert" className="text-danger" />
          <span>{t('shell.workspace.notFound', { slug: state.slug })}</span>
          {remembered ? (
            <Button variant="secondary" size="sm" onClick={() => onForget(state.slug)}>
              {t('shell.workspace.forget')}
            </Button>
          ) : null}
        </div>
      );
    case 'unavailable':
      return (
        <p role="alert" className="text-sm">
          {t('shell.workspace.unavailable')}
        </p>
      );
    case 'invalid':
      return (
        <p role="alert" className="text-sm">
          {t('shell.workspace.invalid')}
        </p>
      );
    case 'checking':
    case 'leaving':
      return (
        <p role="status" className="text-muted-fg text-sm">
          {t('shell.workspace.checking')}
        </p>
      );
    default:
      return null;
  }
}
