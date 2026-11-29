import { Button, Icon } from '@kn/ui';
import type { ReactNode } from 'react';
import { RouteLink, type RouteParams } from './context.tsx';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface ActionButtonProps {
  readonly label: string;
  readonly icon?: string | undefined;
  /** The route it opens, by name. */
  readonly route: string;
  readonly params?: RouteParams | undefined;
  readonly testId?: string | undefined;
}

/**
 * A link that looks like a button (spec p2/34 R20): it opens a route by name and does nothing else.
 * In a `detail.actions` slot the same target joins "More actions" as a menu item.
 */
export function ActionButton({ label, icon, route, params, testId = 'action-button' }: ActionButtonProps): ReactNode {
  return (
    <Button asChild variant="secondary" testId={testId} className="kn-route-button">
      <RouteLink route={route} {...(params === undefined ? {} : { params })}>
        {icon === undefined ? null : <Icon name={icon} />}
        {label}
      </RouteLink>
    </Button>
  );
}

/** `kn.action-button` in a view: the core resolved its props (its `params` bindings); it has no model. */
export function ActionButtonNode({ props }: ViewComponentProps): ReactNode {
  return <ActionButton {...(props as unknown as ActionButtonProps)} />;
}
