/**
 * `kn.recent-items` and `kn.favorites` (kn-dev spec p8/27 R5): renderers of
 * `render-models/kn.recent-items.v1` and `kn.favorites.v1`. The core reads the caller's
 * `ui.recent` setting or personal menu and the records' titles, hides what a read does not
 * return, and decides every text; this draws the links and sends `open {key}` on a plain click
 * (a real `href` stays for a new tab). `hidden` draws nothing.
 */
import { Button, EmptyState, ErrorMessage, Icon, Section, Skeleton, VisuallyHidden } from '@kn/ui';
import type { ReactNode } from 'react';
import { RouteLink } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

interface Link {
  readonly route: string;
  readonly params: Readonly<Record<string, string>>;
}

interface Item {
  readonly key: string;
  readonly label: string;
  readonly icon?: string | null;
  readonly link: Link;
}

/** The shape both models share. */
export interface LinksModel {
  readonly status: 'loading' | 'ready' | 'hidden' | 'error';
  readonly title: string;
  readonly items?: readonly Item[];
  readonly emptyText?: string;
  readonly errorText?: string;
  readonly retryLabel?: string;
}

interface Part {
  readonly root: string;
  readonly empty: string;
  readonly icon: string;
}

const RECENT: Part = { root: 'recent-items-block', empty: 'recent-empty', icon: 'clock' };
const FAVORITES: Part = { root: 'favorites-block', empty: 'favorites-empty', icon: 'star' };

function LinksNode({
  model,
  dispatch,
  testId,
  part,
}: ViewComponentProps<LinksModel> & { readonly part: Part }): ReactNode {
  if (model?.status === 'hidden') {
    return null;
  }
  let body: ReactNode;
  if (model === undefined || model.status === 'loading') {
    body = (
      <div aria-busy="true">
        <VisuallyHidden>{model?.title ?? ''}</VisuallyHidden>
        <Skeleton className="h-6 w-64" />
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
    body = <EmptyState title={model.emptyText ?? ''} icon={part.icon} testId={part.empty} />;
  } else {
    body = (
      <ul className="m-0 flex list-none flex-col gap-1 p-0">
        {(model.items ?? []).map((item) => (
          <li key={item.key}>
            <RouteLink
              route={item.link.route}
              params={item.link.params}
              testId={`${part.root}-link`}
              className="flex items-center gap-2 rounded-md px-2 py-1.5 hover:bg-accent"
              onClick={(event) => {
                // The core navigates (and records nothing else); the href serves a new tab.
                event.preventDefault();
                dispatch('open', { key: item.key });
              }}
            >
              <Icon name={item.icon ?? part.icon} className="text-muted-fg" />
              {item.label}
            </RouteLink>
          </li>
        ))}
      </ul>
    );
  }
  return (
    <div data-testid={testId}>
      <Section title={model?.title ?? ''} testId={part.root}>
        {body}
      </Section>
    </div>
  );
}

export function RecentItemsNode(props: ViewComponentProps<LinksModel>): ReactNode {
  return <LinksNode {...props} part={RECENT} />;
}

export function FavoritesNode(props: ViewComponentProps<LinksModel>): ReactNode {
  return <LinksNode {...props} part={FAVORITES} />;
}
