/**
 * `kn.map`, the web renderer (kn-dev spec p2/45 R23–R28, p2/46 R25): positioned `img` tiles and SVG
 * markers placed by the core, with no map library. The core keeps the view: this renderer reports
 * the area's size (`viewport`), a drag's distance (`pan`), a wheel, pinch or key's zoom (`zoom`),
 * and what was chosen (`select`, `cluster`, `locate`, `openMaps`). The points list is always in
 * the DOM: the map is a supplement, never the only way to the data (R26). Loaded as its own chunk
 * on first use (R45).
 */
import type { RenderModelMap } from '@kn/protocol';
import { Button, ErrorMessage, Icon, Skeleton, useT } from '@kn/ui';
import {
  type KeyboardEvent,
  type PointerEvent,
  type ReactNode,
  useEffect,
  useLayoutEffect,
  useRef,
  useState,
  type WheelEvent,
} from 'react';
import { useSizeClass } from '../layout/useSizeClass.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

/** One arrow key's pan, in pixels. */
export const PAN_STEP = 64;
/** The least time between two wheel zooms. */
const WHEEL_GAP_MS = 150;
/** How far two fingers move apart (or together) before a pinch zooms one level. */
const PINCH_RATIO = 1.4;
const TILE = 256;

const HEIGHT_CLASS: Readonly<Record<string, string>> = { sm: 'h-48', md: 'h-72', lg: 'h-[28rem]' };

type DrawnMap = NonNullable<RenderModelMap['map']>;

const PENDING: RenderModelMap = { data: 'pending', points: [], selected: null, notes: [], map: null, locate: null };

interface Drag {
  readonly id: number;
  readonly x: number;
  readonly y: number;
}

/** The drawn map area: one tab stop, tiles under an SVG layer of markers and clusters. */
function MapArea({
  map,
  name,
  height,
  dispatch,
}: {
  readonly map: DrawnMap;
  readonly name: string;
  readonly height: string;
  readonly dispatch: ViewComponentProps['dispatch'];
}): ReactNode {
  const t = useT();
  const area = useRef<HTMLDivElement>(null);
  const [offset, setOffset] = useState({ x: 0, y: 0 });
  const drags = useRef(new Map<number, Drag & { lastX: number; lastY: number }>());
  const pinch = useRef<number | null>(null);
  const wheelAt = useRef(0);
  const failures = useRef({ failed: 0, loaded: 0, reported: false });
  const view = map.view;

  // The area's size reaches the core (the core never measures).
  useLayoutEffect(() => {
    const element = area.current;
    if (element === null) return undefined;
    const report = (width: number, high: number) => {
      if (width > 0 && high > 0) {
        dispatch('viewport', { width, height: high, scale: globalThis.devicePixelRatio ?? 1 });
      }
    };
    const rect = element.getBoundingClientRect();
    report(rect.width, rect.height);
    if (typeof ResizeObserver === 'undefined') return undefined;
    const observer = new ResizeObserver(([entry]) => {
      if (entry !== undefined) report(entry.contentRect.width, entry.contentRect.height);
    });
    observer.observe(element);
    return () => observer.disconnect();
  }, [dispatch]);

  // A new view is drawn where it is: the drag's offset ends, the tile tally starts again.
  const viewKey = view === null ? '' : `${view.latitude},${view.longitude},${view.zoom}`;
  // biome-ignore lint/correctness/useExhaustiveDependencies: the view is what resets them.
  useEffect(() => {
    setOffset({ x: 0, y: 0 });
    failures.current = { failed: 0, loaded: 0, reported: false };
  }, [viewKey]);

  const tileDone = (ok: boolean) => {
    const tally = failures.current;
    if (ok) tally.loaded += 1;
    else tally.failed += 1;
    // Every tile of the view failed: the provider is down; the list shows alone (R27).
    if (!tally.reported && tally.loaded === 0 && tally.failed >= map.tiles.length && map.tiles.length > 0) {
      tally.reported = true;
      dispatch('tilesFailed');
    }
  };

  const onKeyDown = (event: KeyboardEvent<HTMLDivElement>) => {
    const pans: Readonly<Record<string, [number, number]>> = {
      ArrowLeft: [-PAN_STEP, 0],
      ArrowRight: [PAN_STEP, 0],
      ArrowUp: [0, -PAN_STEP],
      ArrowDown: [0, PAN_STEP],
    };
    const pan = pans[event.key];
    if (pan !== undefined) {
      event.preventDefault();
      dispatch('pan', { dx: pan[0], dy: pan[1] });
    } else if (event.key === '+' || event.key === '=') {
      event.preventDefault();
      dispatch('zoom', { by: 1 });
    } else if (event.key === '-' || event.key === '_') {
      event.preventDefault();
      dispatch('zoom', { by: -1 });
    }
  };

  const local = (event: { clientX: number; clientY: number }) => {
    const rect = area.current?.getBoundingClientRect();
    return { x: event.clientX - (rect?.left ?? 0), y: event.clientY - (rect?.top ?? 0) };
  };

  const onPointerDown = (event: PointerEvent<HTMLDivElement>) => {
    if ((event.target as Element).closest('[data-map-control]') !== null) return;
    drags.current.set(event.pointerId, {
      id: event.pointerId,
      x: event.clientX,
      y: event.clientY,
      lastX: event.clientX,
      lastY: event.clientY,
    });
    event.currentTarget.setPointerCapture?.(event.pointerId);
    if (drags.current.size === 2) {
      const [a, b] = [...drags.current.values()];
      pinch.current = a !== undefined && b !== undefined ? Math.hypot(a.lastX - b.lastX, a.lastY - b.lastY) : null;
    }
  };

  const onPointerMove = (event: PointerEvent<HTMLDivElement>) => {
    const drag = drags.current.get(event.pointerId);
    if (drag === undefined) return;
    drags.current.set(event.pointerId, { ...drag, lastX: event.clientX, lastY: event.clientY });
    if (drags.current.size === 2 && pinch.current !== null) {
      const [a, b] = [...drags.current.values()];
      if (a === undefined || b === undefined) return;
      const apart = Math.hypot(a.lastX - b.lastX, a.lastY - b.lastY);
      const ratio = apart / Math.max(pinch.current, 1);
      if (ratio >= PINCH_RATIO || ratio <= 1 / PINCH_RATIO) {
        const middle = local({ clientX: (a.lastX + b.lastX) / 2, clientY: (a.lastY + b.lastY) / 2 });
        dispatch('zoom', { by: ratio > 1 ? 1 : -1, x: middle.x, y: middle.y });
        pinch.current = apart;
      }
      return;
    }
    if (drags.current.size === 1) setOffset({ x: event.clientX - drag.x, y: event.clientY - drag.y });
  };

  const onPointerUp = (event: PointerEvent<HTMLDivElement>) => {
    const drag = drags.current.get(event.pointerId);
    drags.current.delete(event.pointerId);
    if (drag === undefined) return;
    if (pinch.current !== null) {
      if (drags.current.size < 2) pinch.current = null;
      return;
    }
    const dx = event.clientX - drag.x;
    const dy = event.clientY - drag.y;
    // A drag writes once, on release: the content moved with the pointer, so the view moves back.
    if (Math.abs(dx) + Math.abs(dy) > 2) dispatch('pan', { dx: -dx, dy: -dy });
    else setOffset({ x: 0, y: 0 });
  };

  const onWheel = (event: WheelEvent<HTMLDivElement>) => {
    if (event.deltaY === 0) return;
    const now = Date.now();
    if (now - wheelAt.current < WHEEL_GAP_MS) return;
    wheelAt.current = now;
    const at = local(event);
    dispatch('zoom', { by: event.deltaY < 0 ? 1 : -1, x: at.x, y: at.y });
  };

  const width = view?.width ?? 0;
  const high = view?.height ?? 0;
  return (
    <div
      ref={area}
      data-testid="kn-map-area"
      data-zoom={view?.zoom}
      data-center={view === null ? undefined : `${view.latitude},${view.longitude}`}
      role="application"
      aria-roledescription={t('blocks.map.roleDescription')}
      aria-label={name}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: the map area is one WAI-ARIA application, one tab stop (R26).
      tabIndex={0}
      onKeyDown={onKeyDown}
      onPointerDown={onPointerDown}
      onPointerMove={onPointerMove}
      onPointerUp={onPointerUp}
      onPointerCancel={onPointerUp}
      onWheel={onWheel}
      className={`relative w-full touch-none select-none overflow-hidden rounded-md border border-border bg-muted outline-none focus-visible:ring-2 focus-visible:ring-ring ${height}`}
    >
      <div className="absolute inset-0" style={{ transform: `translate(${offset.x}px, ${offset.y}px)` }}>
        {map.tiles.map((tile) => (
          <img
            key={tile.key}
            src={tile.src}
            alt=""
            aria-hidden="true"
            draggable={false}
            referrerPolicy="no-referrer"
            decoding="async"
            width={TILE}
            height={TILE}
            onLoad={() => tileDone(true)}
            onError={(event) => {
              // A failed tile is a blank cell (R27).
              event.currentTarget.style.visibility = 'hidden';
              tileDone(false);
            }}
            className="pointer-events-none absolute max-w-none"
            style={{ left: tile.left, top: tile.top }}
          />
        ))}
        <svg
          aria-hidden="true"
          className="absolute inset-0 overflow-visible"
          width={width}
          height={high}
          viewBox={`0 0 ${Math.max(width, 1)} ${Math.max(high, 1)}`}
        >
          {map.clusters.map((cluster) => (
            // biome-ignore lint/a11y/noStaticElementInteractions: a pointer shortcut; the list is the keyboard path (R26).
            <g
              key={cluster.id}
              data-testid="kn-map-cluster"
              data-count={cluster.count}
              data-map-control=""
              className="cursor-pointer"
              onClick={() => dispatch('cluster', { id: cluster.id })}
            >
              <circle cx={cluster.left} cy={cluster.top} r={16} className="fill-primary stroke-bg" strokeWidth={2} />
              <text
                x={cluster.left}
                y={cluster.top}
                textAnchor="middle"
                dominantBaseline="central"
                className="fill-primary-fg font-semibold text-xs"
              >
                {cluster.count}
              </text>
            </g>
          ))}
          {map.markers.map((marker) => (
            // biome-ignore lint/a11y/noStaticElementInteractions: a pointer shortcut; the list is the keyboard path (R26).
            <g
              key={marker.key}
              data-testid="kn-map-marker"
              data-key={marker.key}
              data-selected={marker.selected ? 'true' : undefined}
              data-map-control=""
              className="cursor-pointer"
              onClick={() => dispatch('select', { key: marker.key })}
            >
              <title>{marker.label}</title>
              <path
                d={`M${marker.left} ${marker.top} l-8 -14 a9 9 0 1 1 16 0 z`}
                className={marker.selected ? 'fill-danger stroke-bg' : 'fill-primary stroke-bg'}
                strokeWidth={1.5}
              />
            </g>
          ))}
          {map.located === null ? null : (
            <circle
              cx={map.located.left}
              cy={map.located.top}
              r={7}
              className="fill-success stroke-bg"
              strokeWidth={3}
            />
          )}
        </svg>
      </div>
      <div data-map-control="" className="absolute top-2 right-2 flex flex-col gap-1">
        <Button
          size="sm"
          variant="secondary"
          tabIndex={-1}
          aria-label={t('blocks.map.zoomIn')}
          disabled={!map.canZoomIn}
          onClick={() => dispatch('zoom', { by: 1 })}
        >
          <Icon name="plus" className="h-4 w-4" />
        </Button>
        <Button
          size="sm"
          variant="secondary"
          tabIndex={-1}
          aria-label={t('blocks.map.zoomOut')}
          disabled={!map.canZoomOut}
          onClick={() => dispatch('zoom', { by: -1 })}
        >
          <span aria-hidden="true">{t('blocks.map.minus')}</span>
        </Button>
      </div>
      <div
        data-testid="kn-map-attribution"
        className="absolute right-0 bottom-0 max-w-full truncate bg-surface/80 px-1 text-muted-fg text-xs"
      >
        {map.attribution}
      </div>
    </div>
  );
}

/** The points as a list of buttons, always in the DOM (R26). */
function PointList({
  model,
  name,
  hidden,
  dispatch,
}: {
  readonly model: RenderModelMap;
  readonly name: string;
  readonly hidden: boolean;
  readonly dispatch: ViewComponentProps['dispatch'];
}): ReactNode {
  const t = useT();
  return (
    <ul
      data-testid="kn-map-list"
      aria-label={t('blocks.map.points', { name })}
      className={hidden ? 'sr-only' : 'flex max-h-96 flex-col gap-1 overflow-y-auto'}
    >
      {model.points.map((point) => (
        <li key={point.key} className="flex flex-wrap items-baseline gap-x-2">
          <button
            type="button"
            aria-pressed={point.selected}
            onClick={() => dispatch('select', { key: point.key })}
            className={`inline-flex min-h-6 items-center rounded-sm px-1 text-left hover:underline ${point.selected ? 'font-semibold text-primary' : ''}`}
          >
            {point.label}
          </button>
          <span className="text-muted-fg text-xs tabular-nums">{point.coordinates}</span>
          {point.mapsUrl === null ? null : (
            <a
              data-testid="kn-map-open"
              href={point.mapsUrl}
              target="_blank"
              rel="noopener noreferrer"
              className="inline-flex min-h-6 items-center text-primary text-xs underline"
              onClick={(event) => {
                event.preventDefault();
                dispatch('openMaps', { key: point.key });
              }}
            >
              {t('blocks.map.open')}
            </a>
          )}
        </li>
      ))}
    </ul>
  );
}

/** `kn.map` in a view: the points, always as a list, over tiles when the workspace has a provider. */
export function MapNode({ props, model = PENDING, dispatch }: ViewComponentProps<RenderModelMap>): ReactNode {
  const t = useT();
  const [root, sizeClass] = useSizeClass<HTMLElement>();
  const [listOpen, setListOpen] = useState(false);
  const name = typeof props.title === 'string' && props.title !== '' ? props.title : t('blocks.map.name');
  const height = HEIGHT_CLASS[typeof props.height === 'string' ? props.height : 'md'] ?? 'h-72';
  if (model.data === 'pending') {
    return (
      <section ref={root} data-testid="kn-map" aria-label={name} aria-busy="true">
        <Skeleton testId="kn-map-loading" className={`${height} w-full`} />
      </section>
    );
  }
  if (model.data === 'error') {
    return (
      <section ref={root} data-testid="kn-map" aria-label={name}>
        <ErrorMessage
          testId="kn-map-error"
          title={t('blocks.map.failed')}
          onRetry={() => dispatch('$retry')}
          retryLabel={t('blocks.view.retry')}
        />
      </section>
    );
  }
  const map = model.map;
  // compact: the list is a sheet behind its toggle; medium: under the map; expanded: beside it (R28).
  const listHidden = map !== null && sizeClass === 'compact' && !listOpen;
  const beside = map !== null && sizeClass === 'expanded';
  return (
    <section ref={root} data-testid="kn-map" aria-label={name} className="flex flex-col gap-2">
      <div className={beside ? 'grid grid-cols-3 gap-3' : 'flex flex-col gap-2'}>
        {map === null ? null : (
          <div className={beside ? 'col-span-2' : ''}>
            <MapArea map={map} name={name} height={height} dispatch={dispatch} />
          </div>
        )}
        <div className="flex flex-col gap-1">
          {map !== null && sizeClass === 'compact' ? (
            <Button size="sm" variant="secondary" aria-expanded={listOpen} onClick={() => setListOpen((open) => !open)}>
              <Icon name="list" className="h-4 w-4" />
              {t('blocks.map.list')}
            </Button>
          ) : null}
          <PointList model={model} name={name} hidden={listHidden} dispatch={dispatch} />
        </div>
      </div>
      {model.notes.length === 0 ? null : (
        <p data-testid="kn-map-caption" className="text-muted-fg text-xs">
          {model.notes.join(' · ')}
        </p>
      )}
      {model.locate === null ? null : (
        <div className="flex items-center gap-2">
          <Button
            size="sm"
            variant="secondary"
            testId="kn-map-locate"
            disabled={model.locate.status === 'busy'}
            onClick={() => dispatch('locate')}
          >
            <Icon name="map-pin" className="h-4 w-4" />
            {t('blocks.map.locate')}
          </Button>
          <span role="status" className="text-muted-fg text-xs">
            {model.locate.message ?? ''}
          </span>
        </div>
      )}
    </section>
  );
}
