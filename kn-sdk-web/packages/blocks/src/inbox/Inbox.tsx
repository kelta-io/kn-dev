/**
 * `kn.inbox` (kn-dev spec p8/27 R30): a renderer of `render-models/kn.inbox.v1`. The core reads
 * `/api/notifications`, marks a row read when it opens, follows its route and marks all read;
 * this draws the rows and sends `open {key}`, `more {}` and `markAll {}`. An unread row is drawn
 * distinctly and named for assistive technology by `unreadLabel`, never by colour alone. `hidden`
 * draws nothing.
 */
import { Button, EmptyState, ErrorMessage, Icon, Section, Skeleton, VisuallyHidden } from '@kn/ui';
import type { ReactNode } from 'react';
import { RouteLink } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

interface Row {
  readonly key: string;
  readonly title: string;
  readonly body?: string | null;
  readonly unread: boolean;
  readonly unreadLabel?: string | null;
  readonly createdAt: string;
  readonly createdText: string;
  readonly opens: boolean;
}

interface Action {
  readonly label: string;
  readonly busy: boolean;
  readonly failed: boolean;
}

export interface InboxModel {
  readonly status: 'loading' | 'ready' | 'hidden' | 'error';
  readonly title: string;
  readonly items?: readonly Row[];
  readonly emptyText?: string;
  readonly errorText?: string;
  readonly retryLabel?: string;
  readonly viewAll?: {
    readonly label: string;
    readonly link: { readonly route: string; readonly params: Readonly<Record<string, string>> } | null;
  } | null;
  readonly more?: Action | null;
  readonly markAll?: Action | null;
}

function ActionButton({
  action,
  testId,
  onPress,
}: {
  readonly action: Action;
  readonly testId: string;
  readonly onPress: () => void;
}): ReactNode {
  return (
    <Button
      size="sm"
      variant="secondary"
      testId={testId}
      disabled={action.busy}
      aria-busy={action.busy || undefined}
      onClick={onPress}
    >
      {action.label}
    </Button>
  );
}

function InboxRow({
  row,
  dispatch,
}: {
  readonly row: Row;
  readonly dispatch: ViewComponentProps['dispatch'];
}): ReactNode {
  const content = (
    <>
      <Icon name={row.unread ? 'mail' : 'mail-open'} className="mt-0.5 shrink-0 text-muted-fg" />
      <span className="flex min-w-0 flex-col">
        <span className={row.unread ? 'font-semibold' : undefined}>
          {row.unread && row.unreadLabel ? <VisuallyHidden>{`${row.unreadLabel}: `}</VisuallyHidden> : null}
          {row.title}
        </span>
        {row.body ? <span className="truncate text-muted-fg text-sm">{row.body}</span> : null}
        <time dateTime={row.createdAt} className="text-muted-fg text-xs">
          {row.createdText}
        </time>
      </span>
      {row.unread ? <span aria-hidden className="ml-auto size-2 shrink-0 rounded-full bg-primary" /> : null}
    </>
  );
  return (
    <li data-testid="inbox-row" data-key={row.key} data-unread={row.unread ? 'true' : 'false'}>
      <button
        type="button"
        data-testid="inbox-open"
        className="flex w-full items-start gap-2 rounded-md px-2 py-1.5 text-left hover:bg-accent"
        onClick={() => dispatch('open', { key: row.key })}
      >
        {content}
      </button>
    </li>
  );
}

export function InboxNode({ model, dispatch, testId }: ViewComponentProps<InboxModel>): ReactNode {
  if (model?.status === 'hidden') {
    return null;
  }
  let body: ReactNode;
  if (model === undefined || model.status === 'loading') {
    body = (
      <div aria-busy="true" className="flex flex-col gap-2">
        <VisuallyHidden>{model?.title ?? ''}</VisuallyHidden>
        <Skeleton className="h-10 w-full" />
        <Skeleton className="h-10 w-full" />
      </div>
    );
  } else if (model.status === 'error') {
    body = (
      <div className="flex flex-col items-start gap-2">
        <ErrorMessage title={model.errorText ?? ''} />
        <Button size="sm" variant="secondary" onClick={() => dispatch('$retry')}>
          {model.retryLabel ?? ''}
        </Button>
      </div>
    );
  } else if ((model.items ?? []).length === 0) {
    body = <EmptyState title={model.emptyText ?? ''} icon="bell" testId="inbox-empty" />;
  } else {
    body = (
      <>
        <ul className="m-0 flex list-none flex-col gap-1 p-0">
          {(model.items ?? []).map((row) => (
            <InboxRow key={row.key} row={row} dispatch={dispatch} />
          ))}
        </ul>
        <div className="flex flex-wrap items-center gap-2">
          {model.more == null ? null : (
            <ActionButton action={model.more} testId="inbox-more" onPress={() => dispatch('more')} />
          )}
          {model.viewAll?.link == null ? null : (
            <RouteLink
              route={model.viewAll.link.route}
              params={model.viewAll.link.params}
              testId="inbox-view-all"
              className="text-primary text-sm underline-offset-2 hover:underline"
            >
              {model.viewAll.label}
            </RouteLink>
          )}
        </div>
      </>
    );
  }
  const markAll = model?.status === 'ready' ? (model.markAll ?? null) : null;
  return (
    <div data-testid={testId}>
      <Section
        title={model?.title ?? ''}
        testId="inbox-block"
        actions={
          markAll === null ? undefined : (
            <ActionButton action={markAll} testId="inbox-mark-all" onPress={() => dispatch('markAll')} />
          )
        }
      >
        {body}
      </Section>
    </div>
  );
}
