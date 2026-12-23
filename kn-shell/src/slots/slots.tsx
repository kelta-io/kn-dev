// Slot assignments (spec p2/34 R19–R23): the rows the manifest applied to this caller, rendered by
// the route that asks (`target.params.slots: true`) or by a chrome. A row names a view or a
// component of the static table below: metadata never reaches a module by name. Each item has its
// own error boundary, so one failing item leaves the page standing.
import {
  ActionButton,
  type ActionButtonProps,
  ModuleRouteButton,
  type ModuleRouteButtonProps,
  RecordPageProvider,
  type RecordSlotAction,
  type RecordSlotTab,
  useRecordPage,
} from '@kn/blocks';
import { ErrorMessage, useT } from '@kn/ui';
import { Component, type ComponentType, type ReactNode, useCallback, useEffect, useMemo, useState } from 'react';
import { useParams, useSearchParams } from 'react-router';
import type { UiSlotRow } from '../boot/loads.ts';
import { Loading } from '../pages/status.tsx';
import { useCurrentRow } from '../router/navigation.ts';
import { routeNames, text, textList } from '../router/params.ts';
import { parseTarget, resolveBindings, targetKey } from '../router/targets.ts';
import { useShell } from '../shell/context.tsx';

type SlotProps = Readonly<Record<string, unknown>>;

/** The components a slot row may name (placement `slot`). A test holds each key to the catalog. */
export const SLOT_COMPONENTS: Readonly<Record<string, ComponentType<SlotProps>>> = {
  'kn.action-button': (props) => <ActionButton {...(props as unknown as ActionButtonProps)} />,
  'kn.module-route-button': (props) => <ModuleRouteButton {...(props as unknown as ModuleRouteButtonProps)} />,
};

interface AssignedViewProps {
  readonly params?: Readonly<Record<string, string>>;
  readonly name: string;
  readonly area: string;
  readonly notFound?: ReactNode;
  /** The page's own view has the address; a view in a slot item has none (kn-dev spec p8/28 R14a). */
  readonly addressed?: boolean;
  /** The view is the whole page (kn-dev spec p8/35 R7); default `addressed`. */
  readonly page?: boolean;
}

type SlotViewLoad = { readonly component: ComponentType<AssignedViewProps> } | { readonly error: unknown };

/** An assignment's view; `notFound` shows when the caller has none (R12). */
export function AssignedView(props: AssignedViewProps): ReactNode {
  const [loaded, setLoaded] = useState<SlotViewLoad | null>(null);
  useEffect(() => {
    // Keep the runtime lazy without a Suspense fallback delaying the view's first
    // commit and therefore its realtime admission watch.
    let current = true;
    import('../pages/ViewPage.tsx').then(
      ({ SlotView }) => {
        if (current) setLoaded({ component: SlotView });
      },
      (error: unknown) => {
        if (current) setLoaded({ error });
      },
    );
    return () => {
      current = false;
    };
  }, []);
  if (loaded === null) return <Loading />;
  if ('error' in loaded) throw loaded.error;
  const View = loaded.component;
  return <View {...props} />;
}

type DefaultViewLoad = { readonly component: ComponentType<DefaultRecordViewProps> } | { readonly error: unknown };

interface DefaultRecordViewProps {
  readonly collection: string;
  readonly id: string;
  readonly fallback: ReactNode;
}

/**
 * The default record page through the core (kn-dev spec ops/ui-ledger R23), loaded with the view
 * runtime's lazy chunk as an assigned view is.
 */
export function DefaultRecordPage(props: DefaultRecordViewProps): ReactNode {
  const [loaded, setLoaded] = useState<DefaultViewLoad | null>(null);
  useEffect(() => {
    let current = true;
    import('../pages/ViewPage.tsx').then(
      ({ DefaultRecordView }) => {
        if (current) setLoaded({ component: DefaultRecordView });
      },
      (error: unknown) => {
        if (current) setLoaded({ error });
      },
    );
    return () => {
      current = false;
    };
  }, []);
  if (loaded === null) return <Loading />;
  if ('error' in loaded) return props.fallback;
  const View = loaded.component;
  return <View {...props} />;
}

function SlotPlaceholder({ componentKey }: { readonly componentKey: string }): ReactNode {
  const t = useT();
  return <ErrorMessage testId="slot-unknown" title={t('shell.slot.unknown', { key: componentKey })} />;
}

function SlotFailed(): ReactNode {
  const t = useT();
  return <ErrorMessage testId="slot-failed" title={t('shell.slot.failed')} />;
}

class SlotBoundary extends Component<{ readonly children: ReactNode }, { readonly failed: boolean }> {
  override state = { failed: false };

  static getDerivedStateFromError(): { readonly failed: boolean } {
    return { failed: true };
  }

  override render(): ReactNode {
    return this.state.failed ? <SlotFailed /> : this.props.children;
  }
}

function SlotTarget({
  row,
  components,
}: {
  readonly row: UiSlotRow;
  readonly components: Readonly<Record<string, ComponentType<SlotProps>>>;
}): ReactNode {
  const pathParams = useParams();
  const target = parseTarget(row.target);
  if (target.kind === 'view') {
    return <AssignedView name={target.ref} area={row.area} />;
  }
  const Item = target.kind === 'component' ? components[target.ref] : undefined;
  if (target.kind !== 'component' || Item === undefined) {
    return <SlotPlaceholder componentKey={targetKey(target)} />;
  }
  return <Item {...(resolveBindings(target.params, pathParams) as SlotProps)} />;
}

/** One row, inside its own error boundary. */
export function SlotItem({
  row,
  components = SLOT_COMPONENTS,
}: {
  readonly row: UiSlotRow;
  readonly components?: Readonly<Record<string, ComponentType<SlotProps>>>;
}): ReactNode {
  return (
    <SlotBoundary key={row.name}>
      <SlotTarget row={row} components={components} />
    </SlotBoundary>
  );
}

function slotItems(rows: readonly UiSlotRow[]): ReactNode {
  return rows.length === 0 ? undefined : rows.map((row) => <SlotItem key={row.name} row={row} />);
}

export interface RouteSlots {
  /** The `detail.page` or `form.page` view's name. */
  readonly page: (slot: 'detail.page' | 'form.page') => { readonly name: string; readonly area: string } | null;
  readonly actions: readonly RecordSlotAction[];
  readonly tabs: readonly RecordSlotTab[];
  readonly rail: ReactNode;
  readonly toolbar: ReactNode;
  readonly sections: ReactNode;
}

function strings(value: unknown): Readonly<Record<string, string>> {
  const entries = typeof value === 'object' && value !== null ? Object.entries(value) : [];
  return Object.fromEntries(entries.filter((entry): entry is [string, string] => typeof entry[1] === 'string'));
}

/** A `detail.actions` row as a More actions item: a route to open, or a disabled placeholder. */
function slotAction(
  row: UiSlotRow,
  pathParams: Readonly<Record<string, string | undefined>>,
  placeholder: (key: string) => string,
): RecordSlotAction {
  const target = parseTarget(row.target);
  if (target.kind !== 'component' || target.ref !== 'kn.action-button') {
    return { key: row.name, label: placeholder(targetKey(target)) };
  }
  const props = resolveBindings(target.params, pathParams) as SlotProps;
  return {
    key: row.name,
    label: typeof props.label === 'string' ? props.label : row.name,
    ...(typeof props.icon === 'string' ? { icon: props.icon } : {}),
    ...(typeof props.route === 'string' ? { route: props.route } : {}),
    params: strings(props.params),
  };
}

/**
 * The slot items of this route for one collection: nothing unless the route asks, and only rows
 * of the route's area (R19), so an app assignment never changes a setup screen.
 */
export function useRouteSlots(asked: unknown, collection: string | null): RouteSlots {
  const t = useT();
  const { slotAssignments } = useShell();
  const area = useCurrentRow()?.area ?? 'app';
  const pathParams = useParams();
  return useMemo(() => {
    const rows =
      asked === true ? slotAssignments.filter((row) => row.area === area && row.collection === collection) : [];
    const of = (slot: string): UiSlotRow[] => rows.filter((row) => row.slot === slot);
    return {
      page: (slot) => {
        const row = of(slot)[0];
        const target = parseTarget(row?.target);
        return row !== undefined && target.kind === 'view' ? { name: target.ref, area: row.area } : null;
      },
      actions: of('detail.actions').map((row) =>
        slotAction(row, pathParams, (key) => t('shell.slot.unknown', { key })),
      ),
      tabs: of('detail.tab').map((row) => ({
        name: row.name,
        label: row.title ?? row.name,
        content: <SlotItem row={row} />,
      })),
      rail: slotItems(of('detail.rail')),
      toolbar: slotItems(of('list.toolbar')),
      sections: slotItems(of('form.section')),
    };
  }, [asked, slotAssignments, area, collection, pathParams, t]);
}

/** The open tab, as `?tab=<name>` (spec p2/34 R21). */
export function useTabParam(): { readonly tab: string | undefined; readonly onTabChange: (name: string) => void } {
  const [params, setParams] = useSearchParams();
  const onTabChange = useCallback(
    (name: string) => {
      setParams(
        (current) => {
          current.set('tab', name);
          return current;
        },
        { replace: true },
      );
    },
    [setParams],
  );
  return { tab: params.get('tab') ?? undefined, onTabChange };
}

/** The page slot each record block takes; a list has none. */
const RECORD_BLOCKS: Readonly<Record<string, 'detail.page' | 'form.page' | null>> = {
  'kn.record-detail': 'detail.page',
  'kn.record-form': 'form.page',
  'kn.record-list': null,
};

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** The view's top-level record block that names its collection, if any. */
function recordBlock(
  nodes: readonly unknown[],
): { readonly type: string; readonly props: Readonly<Record<string, unknown>> } | null {
  for (const node of nodes) {
    if (isObject(node) && typeof node.type === 'string' && Object.hasOwn(RECORD_BLOCKS, node.type)) {
      const props = isObject(node.props) ? node.props : {};
      if (text(props.collection) !== null) {
        return { type: node.type, props };
      }
    }
  }
  return null;
}

/**
 * A `view` route that asks for slots (R19): the view's top-level record block takes the route's
 * slot items, as the shell's own record pages do, and its page slot (`detail.page`, `form.page`)
 * replaces the view, which stays the fallback. A view with no such block renders as it is, under the
 * same provider with the outer page's value, so the view never remounts when its tree gains one.
 */
export function ViewRouteSlots({
  nodes,
  children,
}: {
  readonly nodes: readonly unknown[];
  readonly children: ReactNode;
}): ReactNode {
  const block = recordBlock(nodes);
  const collection = block === null ? null : text(block.props.collection);
  const slots = useRouteSlots(collection !== null, collection);
  const { tab, onTabChange } = useTabParam();
  const outer = useRecordPage();
  if (block === null) {
    // The same element either way: a view's tree changes from no record block to one as it
    // renders, and a changed wrapper would remount the view under it, reopening its session (a
    // new session starts with no nodes, so it would flip back and loop).
    return <RecordPageProvider {...outer}>{children}</RecordPageProvider>;
  }
  const pageSlot = RECORD_BLOCKS[block.type] ?? null;
  const view = pageSlot === null ? null : slots.page(pageSlot);
  return (
    <RecordPageProvider
      routes={routeNames(block.props.routes) ?? undefined}
      actions={textList(block.props.actions)}
      slotActions={slots.actions}
      tabs={slots.tabs}
      tab={tab}
      onTabChange={onTabChange}
      rail={slots.rail}
      toolbar={slots.toolbar}
      sections={slots.sections}
    >
      {view === null ? children : <AssignedView name={view.name} area={view.area} notFound={children} page />}
    </RecordPageProvider>
  );
}

/** `shell.header` and `shell.overlay` of a chrome: rows of its area only (R22). */
export function ChromeSlots({
  slot,
  area,
}: {
  readonly slot: 'shell.header' | 'shell.overlay';
  readonly area: 'app' | 'setup';
}): ReactNode {
  const { slotAssignments } = useShell();
  return slotItems(slotAssignments.filter((row) => row.slot === slot && row.area === area));
}
