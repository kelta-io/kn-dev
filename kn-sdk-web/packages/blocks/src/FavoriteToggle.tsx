import type { RenderModelFavoriteToggle } from '@kn/protocol';
import { Button, Icon, toast, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef } from 'react';
import { type RouteParams, useBlocks } from './context.tsx';
import { type FavoriteLink, hasFavorite, useFavorites } from './favorites.ts';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface FavoriteToggleProps {
  /** The route to favorite. Absent: the page the shell is on. */
  readonly route?: string | undefined;
  /** The route's parameters, exactly. */
  readonly params?: RouteParams | undefined;
  /** Called after the change was saved. */
  readonly onChange?: (() => void) | undefined;
  readonly testId?: string | undefined;
}

/** The star button both entries draw. */
function FavoriteButton({
  active,
  disabled,
  onToggle,
  testId,
}: {
  readonly active: boolean;
  readonly disabled: boolean;
  readonly onToggle: () => void;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const label = t(active ? 'blocks.favorite.remove' : 'blocks.favorite.add');
  return (
    <Button
      variant="ghost"
      size="icon"
      testId={testId}
      aria-pressed={active}
      aria-label={label}
      title={label}
      disabled={disabled}
      onClick={onToggle}
    >
      <Icon name="star" {...(active ? { className: 'fill-current' } : {})} />
    </Button>
  );
}

/**
 * `kn.favorite-toggle` in a view (kn-dev spec p2/22 → Favorites, p2/46 R25): the core reads the
 * caller's menu and writes the toggle; this draws `render-models/kn.favorite-toggle.v1` and sends
 * `toggle`. A failed write says so once, as a toast.
 */
export function FavoriteToggleNode({ model, dispatch }: ViewComponentProps<RenderModelFavoriteToggle>): ReactNode {
  const t = useT();
  const failed = model?.failed === true;
  const said = useRef(failed);
  useEffect(() => {
    if (failed && !said.current) {
      toast(t('blocks.favorite.failed'), 'danger');
    }
    said.current = failed;
  }, [failed, t]);
  if (model === undefined || !model.shown) {
    return null;
  }
  return (
    <FavoriteButton
      active={model.active}
      disabled={model.status !== 'ready' || model.pending}
      onToggle={() => dispatch('toggle')}
      testId="favorite-toggle"
    />
  );
}

function Toggle({
  link,
  onChange,
  testId,
}: {
  readonly link: FavoriteLink;
  readonly onChange: FavoriteToggleProps['onChange'];
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const favorites = useFavorites();
  const active = favorites.row !== null && hasFavorite(favorites.row.items, link);
  return (
    <FavoriteButton
      active={active}
      disabled={!favorites.ready || favorites.pending}
      onToggle={() => {
        favorites.toggle(link).then(
          () => onChange?.(),
          () => toast(t('blocks.favorite.failed'), 'danger'),
        );
      }}
      testId={testId}
    />
  );
}

/**
 * Code only, outside a view: adds a link to the caller's personal menu, or removes it (spec p2/22
 * → Favorites), reading the menu itself. `RecordList`, `RecordDetail` and `RecordListViews` place
 * it in their headers. The first one creates the menu. It renders nothing when it has no route
 * and the shell names no current page.
 */
export function FavoriteToggle({
  route,
  params,
  onChange,
  testId = 'favorite-toggle',
}: FavoriteToggleProps): ReactNode {
  const { navigation } = useBlocks();
  const link = route === undefined ? (navigation.current?.() ?? null) : { route, params };
  if (link === null) {
    return null;
  }
  return <Toggle link={link as FavoriteLink} onChange={onChange} testId={testId} />;
}
