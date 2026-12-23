/**
 * `kn.split-view`, the web renderer (kn-dev spec p2/45 R37–R40, p2/46 R25). The core decides
 * what each size class shows, the primary's percent (the user's `ui.layout.split`) and whether the
 * detail is mounted at all; this file picks the layout by its own width (p2/44 R2), draws the WAI-ARIA
 * window splitter, and makes the browser's Back clear a compact selection through a history entry
 * of its own, restored while the detail holds unsaved work so the core can ask (kn-dev spec p8/30
 * R14a); back in the list it focuses the row last chosen (R17). It sends `back`, `divider {key}` and
 * `resize {percent}`.
 */
import type { RenderModelSplitView } from '@kn/protocol';
import { Button, EmptyState, Icon, useT } from '@kn/ui';
import { type KeyboardEvent, type PointerEvent, type ReactNode, useEffect, useRef, useState } from 'react';
import { useSizeClass } from '../layout/useSizeClass.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

const EMPTY: RenderModelSplitView = {
  selected: false,
  compact: { pane: 'primary' },
  medium: { ratio: 0.4, resizable: false },
  expanded: { ratio: 0.35, resizable: true },
  percent: 35,
  min: 20,
  max: 60,
  collapsed: false,
  unsaved: false,
};

/** The history entry a compact selection pushed, so the browser's Back clears it. */
const MARK = 'knSplitView';

function marked(state: unknown, node: string): boolean {
  return typeof state === 'object' && state !== null && (state as Record<string, unknown>)[MARK] === node;
}

const KEYS = new Set(['ArrowLeft', 'ArrowRight', 'Home', 'End', 'Enter']);

/** `kn.split-view` in a view: a list or tree beside the chosen item. */
export function SplitViewNode({
  nodeId,
  props,
  model = EMPTY,
  slots,
  dispatch,
}: ViewComponentProps<RenderModelSplitView>): ReactNode {
  const t = useT();
  const detail = useRef<HTMLElement>(null);
  const [root, size] = useSizeClass<HTMLDivElement>();
  const [dragging, setDragging] = useState<number | null>(null);
  const pushed = useRef(false);
  const unsaved = useRef(model.unsaved);
  unsaved.current = model.unsaved;
  const showed = useRef(false);
  const primaryLabel = typeof props.primaryLabel === 'string' ? props.primaryLabel : t('blocks.splitView.primary');
  const detailLabel = typeof props.detailLabel === 'string' ? props.detailLabel : t('blocks.splitView.detail');
  const emptyTitle = typeof props.emptyTitle === 'string' ? props.emptyTitle : t('blocks.splitView.empty');
  const compact = size === 'compact';
  const showsDetail = compact && model.compact.pane === 'detail';

  // Compact: a selection is a step forward in the browser's history, and Back steps out of it.
  useEffect(() => {
    if (!showsDetail || typeof window === 'undefined') return;
    if (!marked(window.history.state, nodeId)) {
      window.history.pushState({ ...(window.history.state ?? {}), [MARK]: nodeId }, '');
      pushed.current = true;
    }
    detail.current?.focus();
  }, [showsDetail, nodeId]);
  useEffect(() => {
    if (typeof window === 'undefined') return undefined;
    const popped = (): void => {
      if (pushed.current && !marked(window.history.state, nodeId)) {
        // Unsaved work: keep the entry, the core asks before the pane leaves.
        if (unsaved.current) window.history.pushState({ ...(window.history.state ?? {}), [MARK]: nodeId }, '');
        else pushed.current = false;
        dispatch('back');
      }
    };
    window.addEventListener('popstate', popped);
    return () => window.removeEventListener('popstate', popped);
  }, [dispatch, nodeId]);

  // The pane left the detail without Back (a discard): drop the entry it pushed.
  useEffect(() => {
    if (model.selected || typeof window === 'undefined') return;
    if (pushed.current && marked(window.history.state, nodeId)) {
      pushed.current = false;
      window.history.back();
    }
  }, [model.selected, nodeId]);
  // Back in the list: focus the row last chosen.
  useEffect(() => {
    if (showsDetail) {
      showed.current = true;
      return;
    }
    if (!showed.current || !compact || model.lastChosen === undefined) return;
    const row = [...(root.current?.querySelectorAll<HTMLElement>('[data-record-key]') ?? [])].find(
      (each) => each.dataset.recordKey === model.lastChosen,
    );
    if (row === undefined) return;
    showed.current = false;
    const target = row.querySelector<HTMLElement>('button,a') ?? row;
    target.focus();
  });

  function back(): void {
    if (pushed.current && marked(window.history.state, nodeId)) {
      window.history.back();
    } else {
      pushed.current = false;
      dispatch('back');
    }
  }

  const primary = (
    <section aria-label={primaryLabel} data-testid="kn-split-view-primary" className="min-w-0 overflow-auto">
      {slots.primary}
    </section>
  );
  const detailPane = (
    <section
      ref={detail}
      aria-label={detailLabel}
      data-testid="kn-split-view-detail"
      tabIndex={-1}
      className="min-w-0 overflow-auto outline-none"
    >
      {showsDetail ? (
        <Button variant="ghost" size="sm" testId="kn-split-view-back" onClick={back}>
          <Icon name="arrow-left" />
          {t('blocks.splitView.back')}
        </Button>
      ) : null}
      {model.selected ? slots.detail : <EmptyState testId="kn-split-view-empty" title={emptyTitle} />}
    </section>
  );

  if (compact) {
    return (
      <div ref={root} data-testid="kn-split-view" data-size="compact" className="flex flex-col gap-3">
        {showsDetail ? detailPane : primary}
      </div>
    );
  }
  const layout = size === 'medium' ? model.medium : model.expanded;
  const percent = dragging ?? (size === 'medium' ? Math.round(layout.ratio * 100) : model.percent);
  const resizable = size === 'expanded' && layout.resizable;
  const columns = model.collapsed ? 'auto 1fr' : resizable ? `${percent}% auto 1fr` : `${percent}% 1fr`;

  function key(event: KeyboardEvent<HTMLDivElement>): void {
    if (!KEYS.has(event.key)) return;
    event.preventDefault();
    dispatch('divider', { key: event.key });
  }
  function drag(event: PointerEvent<HTMLDivElement>): void {
    const box = root.current?.getBoundingClientRect();
    if (box === undefined || box.width === 0) return;
    const next = Math.round(((event.clientX - box.left) / box.width) * 100);
    setDragging(Math.min(model.max, Math.max(model.min, next)));
  }
  return (
    <div
      ref={root}
      data-testid="kn-split-view"
      data-size={size}
      className="grid min-h-0 gap-0"
      style={{ gridTemplateColumns: columns }}
    >
      {model.collapsed ? null : primary}
      {resizable || model.collapsed ? (
        // biome-ignore lint/a11y/useSemanticElements: the WAI-ARIA window splitter is a focusable separator.
        <div
          role="separator"
          tabIndex={0}
          aria-orientation="vertical"
          aria-label={t('blocks.splitView.divider')}
          aria-valuenow={model.collapsed ? model.min : percent}
          aria-valuemin={model.min}
          aria-valuemax={model.max}
          data-testid="kn-split-view-divider"
          className="w-1.5 cursor-col-resize bg-border focus-visible:bg-primary"
          onKeyDown={key}
          onPointerDown={(event) => {
            event.currentTarget.setPointerCapture?.(event.pointerId);
            drag(event);
          }}
          onPointerMove={(event) => {
            if (dragging !== null) drag(event);
          }}
          onPointerUp={() => {
            if (dragging !== null) dispatch('resize', { percent: dragging });
            setDragging(null);
          }}
        />
      ) : null}
      {detailPane}
    </div>
  );
}
