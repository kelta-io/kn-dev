/**
 * `kn.dashboard` and `kn.dashboard-tile`, the web renderer (kn-dev spec p2/45 R41–R44, p2/46
 * R25). The core's `dashboardLayout` places every tile for each size class; this file picks the
 * class by the dashboard's own width (p2/44 R2) and puts each tile on the grid where the model
 * says. Tiles stay in slot order in the DOM, so reading order is visual order. The dashboard
 * reads nothing: each tile's child reads its own sources.
 */
import type { RenderModelDashboard, RenderModelDashboardPlacement, RenderModelDashboardTile } from '@kn/protocol';
import { type CSSProperties, createContext, type ReactNode, useContext, useMemo } from 'react';
import { useSizeClass } from '../layout/useSizeClass.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

/** Each tile's placement in the dashboard's current size class, by node id. */
const Placements = createContext<ReadonlyMap<string, RenderModelDashboardPlacement>>(new Map());

const EMPTY: RenderModelDashboard = {
  columns: { compact: 2, medium: 2, expanded: 4 },
  placements: { compact: [], medium: [], expanded: [] },
};

/** A grid row's least height, so a tile's pending skeleton already has its final size (R43). */
const ROW = '9rem';

/** `kn.dashboard` in a view: a titled region of tiles. */
export function DashboardNode({ props, model = EMPTY, slots }: ViewComponentProps<RenderModelDashboard>): ReactNode {
  const [root, size] = useSizeClass<HTMLElement>();
  const title = typeof props.title === 'string' ? props.title : undefined;
  const placements = useMemo(
    () => new Map(model.placements[size].map((placement) => [placement.key, placement] as const)),
    [model, size],
  );
  const grid: CSSProperties = {
    display: 'grid',
    gridTemplateColumns: `repeat(${model.columns[size]}, minmax(0, 1fr))`,
    gridAutoRows: `minmax(${ROW}, auto)`,
    gap: '1rem',
  };
  return (
    <section ref={root} data-testid="kn-dashboard" data-size={size} aria-label={title} className="flex flex-col gap-3">
      {title === undefined ? null : <h2 className="font-semibold text-xl">{title}</h2>}
      {slots.toolbar === undefined ? null : <div className="flex flex-wrap items-end gap-2">{slots.toolbar}</div>}
      <Placements.Provider value={placements}>
        <div style={grid}>{slots.tiles}</div>
      </Placements.Provider>
    </section>
  );
}

/**
 * `kn.dashboard-tile`: one titled section on its dashboard's grid. The section is named by the model's
 * title; the heading is drawn for the tile's own `title` only, since a child draws the title it lent.
 */
export function DashboardTileNode({
  nodeId,
  props,
  model,
  slots,
}: ViewComponentProps<RenderModelDashboardTile>): ReactNode {
  const placement = useContext(Placements).get(nodeId);
  const title = model?.title ?? undefined;
  const heading = typeof props.title === 'string' && props.title !== '' ? props.title : undefined;
  const style: CSSProperties =
    placement === undefined
      ? {}
      : {
          gridColumn: `${placement.column} / span ${placement.span}`,
          gridRow: `${placement.row} / span ${placement.rows}`,
        };
  return (
    <section
      data-testid="kn-dashboard-tile"
      data-key={nodeId}
      data-span={placement?.span}
      aria-label={title}
      style={style}
      className="flex min-w-0 flex-col gap-2 rounded-lg border border-border bg-surface p-3"
    >
      {heading === undefined ? null : <h3 className="font-medium text-muted-fg text-sm">{heading}</h3>}
      <div className="min-h-0 flex-1">{slots.child}</div>
    </section>
  );
}
