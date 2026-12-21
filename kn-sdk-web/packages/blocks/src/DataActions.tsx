/**
 * Data-defined record actions drawn from the core's render model (kn-dev spec p8/23 R16, R18, R19,
 * R21): one item shape for the header's buttons and the More menu. The core decides everything
 * (gates, order, busy, disabled reason); the renderer draws the label, icon, tone and state and
 * sends `action {key}` or follows the item's `link`. There is no per-action code here.
 */
import type { RenderModelRecordHeaderAction } from '@kn/protocol';
import { Button, Icon, type MenuItem } from '@kn/ui';
import type { ReactNode } from 'react';
import { RouteLink } from './context.tsx';

/** Whether `item` is a data-defined action: only those carry `busy` (a code action has key and label). */
export function isDataAction(item: RenderModelRecordHeaderAction): boolean {
  return item.busy !== undefined;
}

/** A link item's `query` as the router's string map. */
function queryOf(
  link: NonNullable<RenderModelRecordHeaderAction['link']>,
): Readonly<Record<string, string>> | undefined {
  const query = (link as { readonly query?: Readonly<Record<string, unknown>> }).query;
  return query === undefined
    ? undefined
    : Object.fromEntries(Object.entries(query).map(([name, value]) => [name, String(value)]));
}

/** One header button: a link follows, anything else sends `action {key}`; busy or disabled does neither. */
export function ActionButton({
  item,
  primary,
  dispatch,
}: {
  readonly item: RenderModelRecordHeaderAction;
  readonly primary: boolean;
  readonly dispatch: (name: string, payload?: unknown) => void;
}): ReactNode {
  const variant = item.tone === 'danger' ? 'danger' : primary || item.tone === 'primary' ? 'primary' : 'secondary';
  const blocked = item.disabled !== undefined || item.busy === true;
  const common = {
    variant,
    testId: 'record-header-action',
    'data-key': item.key,
    ...(item.busy === true ? { 'aria-busy': true } : {}),
    ...(item.disabled === undefined ? {} : { title: item.disabled.reason }),
  } as const;
  const icon = item.icon === undefined ? null : <Icon name={item.icon} />;
  if (item.link !== undefined && !blocked) {
    const query = queryOf(item.link);
    return (
      <Button asChild {...common}>
        <RouteLink route={item.link.route} params={item.link.params} {...(query === undefined ? {} : { query })}>
          {icon}
          {item.label}
        </RouteLink>
      </Button>
    );
  }
  return (
    <Button {...common} disabled={blocked} onClick={() => dispatch('action', { key: item.key })}>
      {icon}
      {item.label}
    </Button>
  );
}

/** The header's buttons for the core's items. */
export function ActionButtons({
  items,
  dispatch,
}: {
  readonly items: readonly RenderModelRecordHeaderAction[];
  readonly dispatch: (name: string, payload?: unknown) => void;
}): ReactNode {
  return (
    <div className="flex flex-wrap items-center gap-2">
      {items.map((item, index) => (
        <ActionButton key={item.key} item={item} primary={index === 0} dispatch={dispatch} />
      ))}
    </div>
  );
}

/** One More-menu entry for a data-defined item; `navigate` follows a link. */
export function dataMenuItem(
  item: RenderModelRecordHeaderAction,
  dispatch: (name: string, payload?: unknown) => void,
  navigate: (route: string, params: Readonly<Record<string, string>>, query?: Readonly<Record<string, string>>) => void,
): MenuItem {
  const blocked = item.disabled !== undefined || item.busy === true;
  const link = item.link;
  return {
    key: item.key,
    label: item.disabled === undefined ? item.label : `${item.label} (${item.disabled.reason})`,
    ...(item.icon === undefined ? {} : { icon: item.icon }),
    ...(item.tone === 'danger' ? { tone: 'danger' as const } : {}),
    ...(blocked ? { disabled: true } : {}),
    onSelect: () => {
      if (blocked) return;
      if (link === undefined) {
        dispatch('action', { key: item.key });
      } else {
        navigate(link.route, link.params as Readonly<Record<string, string>>, queryOf(link));
      }
    },
  };
}
