/**
 * The web renderer of the shared core's render tree (kn-dev spec p2/46 R16, R26–R30). The core
 * decides everything a node shows: its status, its resolved props, its model, its failure, whether
 * it is a dialog. This file only draws a node of the session's `TreeStore` through the registry and
 * turns a widget's interaction into an event. Each node reads its own record, so a patch redraws
 * only the nodes it names. A render fault stays at its node.
 */

import { Button, Dialog, ErrorMessage, Skeleton, useT } from '@kn/ui';
import type { NodeRecord, OpenOptions, OpenTarget, RouteHistory, TreeStore } from '@kn/ui-core';
import {
  Component,
  createContext,
  type ErrorInfo,
  type ReactNode,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { useViewportSizeClass } from '../web/viewport.ts';
import { createViewRegistry, type TableContext, type TableRole, type ViewRegistry } from './registry.tsx';
import { ChildNodeContext, CoreRuntimeContext, DrawerCloseContext } from './runtime.ts';
import { ViewError, ViewLoading, ViewNotFound } from './states.tsx';

// Built on first use: blocks such as `kn.record-detail` import `NodeView` from here, and the
// registry imports them, so building it at module load would read the table before it exists.
let defaultRegistry: ViewRegistry | undefined;
function defaultViewRegistry(): ViewRegistry {
  defaultRegistry ??= createViewRegistry();
  return defaultRegistry;
}

const FAILURE_MESSAGES: Readonly<Record<string, string>> = {
  VIEW_STATE_INVALID: 'blocks.view.stateInvalid',
  VIEW_ACTION_FAILED: 'blocks.view.actionFailed',
  VIEW_ACTION_UNRESOLVED: 'blocks.view.actionUnresolved',
  VIEW_ADAPTER_UNAVAILABLE: 'blocks.view.adapterUnavailable',
};

interface Session {
  readonly store: TreeStore;
  readonly registry: ViewRegistry;
  dispatch(node: string, name: string, payload?: unknown): void;
}

const SessionContext = createContext<Session | null>(null);
const Table = createContext<TableContext>(null);

function useSession(): Session {
  const value = useContext(SessionContext);
  if (value === null) throw new Error('useSession: no view above this node');
  return value;
}

/** The record of node `id`, redrawn only when that record changes. */
export function useNode(id: string): NodeRecord | undefined {
  const { store } = useSession();
  const subscribe = useCallback((listener: () => void) => store.subscribe(id, listener), [store, id]);
  const read = useCallback(() => store.node(id), [store, id]);
  return useSyncExternalStore(subscribe, read, read);
}

/** What a table's parent needs around a child that is not the part it expects. */
function Fit({ role, children }: { readonly role?: TableRole | undefined; readonly children: ReactNode }): ReactNode {
  const context = useContext(Table);
  if (context === null) return children;
  const inner = <Table.Provider value={null}>{children}</Table.Provider>;
  if (context === 'cells') return role === 'cell' ? children : <td>{inner}</td>;
  if (context === 'rows') {
    if (role === 'row') return children;
    return (
      <tr>
        <td>{inner}</td>
      </tr>
    );
  }
  if (role === 'section') return children;
  return (
    <tbody>
      <tr>
        <td>{inner}</td>
      </tr>
    </tbody>
  );
}

function BoundaryFault({ nodeId, onRetry }: { readonly nodeId: string; readonly onRetry: () => void }): ReactNode {
  const t = useT();
  return (
    <ErrorMessage
      testId={`view-node-${nodeId}-error`}
      title={t('blocks.view.nodeError')}
      onRetry={onRetry}
      retryLabel={t('blocks.view.retry')}
    />
  );
}

/** A render fault stops here: its message is fixed, so no record or stack reaches the page. */
class NodeBoundary extends Component<
  { readonly nodeId: string; readonly children: ReactNode },
  { readonly failed: boolean }
> {
  override state = { failed: false };

  static getDerivedStateFromError(): { readonly failed: boolean } {
    return { failed: true };
  }

  override componentDidCatch(_error: unknown, _info: ErrorInfo): void {
    // Deliberately silent: the error may hold record values.
  }

  override render(): ReactNode {
    if (this.state.failed) {
      return <BoundaryFault nodeId={this.props.nodeId} onRetry={() => this.setState({ failed: false })} />;
    }
    return this.props.children;
  }
}

/** The last failed action of a node (R45): its own copy, else its code's; Retry and Cancel. */
function FailureNotice({ node }: { readonly node: NodeRecord }): ReactNode {
  const { dispatch } = useSession();
  const t = useT();
  const failure = node.failure;
  if (failure === undefined) return null;
  const own = failure.message;
  const title =
    own === undefined
      ? t(FAILURE_MESSAGES[failure.code] ?? 'blocks.view.actionFailed')
      : (own.text ?? t(own.fallback, own.values));
  return (
    <div data-code={failure.code}>
      <ErrorMessage testId={`view-node-${node.id}-error`} title={title}>
        <div className="flex gap-2">
          {failure.retryable ? (
            <Button variant="secondary" size="sm" onClick={() => dispatch(node.id, '$retry')}>
              {t('blocks.view.retry')}
            </Button>
          ) : null}
          <Button variant="ghost" size="sm" onClick={() => dispatch(node.id, '$dismiss')}>
            {t('blocks.view.cancel')}
          </Button>
        </div>
      </ErrorMessage>
    </div>
  );
}

/** A report's block without an answer (kn-dev spec p11/02 R36): what happened, and what to do. */
function Stopped({
  nodeId,
  text,
  action,
}: {
  readonly nodeId: string;
  readonly text: string;
  readonly action: string | null;
}): ReactNode {
  const { dispatch } = useSession();
  return (
    <div
      data-testid={`view-node-${nodeId}-stopped`}
      className="flex min-h-24 flex-col items-center justify-center gap-2 rounded-lg border border-border border-dashed bg-surface p-4 text-center text-muted-fg text-sm"
    >
      <p>{text}</p>
      {action === null ? null : (
        <Button variant="secondary" size="sm" onClick={() => dispatch(nodeId, '$background')}>
          {action}
        </Button>
      )}
    </div>
  );
}

/** A node that is not drawn ready: loading, a node-local error, or a key this renderer lacks. */
function NodeStatus({ node }: { readonly node: NodeRecord }): ReactNode {
  const { dispatch } = useSession();
  const t = useT();
  const testId = node.testId;
  if (node.status === 'error' && node.error?.code === 'VIEW_VISIBILITY_FAILED') {
    // Hidden, with a local diagnostic: a failed guard never shows its subtree.
    return <span hidden data-testid={`${testId}-error`} />;
  }
  const inline = node.kind === 'text';
  const stopped = node.report?.stopped;
  const body =
    stopped != null ? (
      <Stopped nodeId={node.id} text={stopped.text} action={stopped.action} />
    ) : node.status === 'pending' ? (
      <Skeleton testId={`${testId}-loading`} className={inline ? 'inline-block h-4 w-24' : 'h-6 w-full'} />
    ) : node.status === 'unsupported' ? (
      <ErrorMessage testId={`${testId}-unsupported`} title={t('blocks.view.unsupported')} />
    ) : (
      <ErrorMessage
        testId={`${testId}-error`}
        title={t('blocks.view.nodeError')}
        {...(node.error?.retryable === true
          ? { onRetry: () => dispatch(node.id, '$retry'), retryLabel: t('blocks.view.retry') }
          : {})}
      />
    );
  return inline ? (
    <span data-testid={testId} className="contents">
      {body}
    </span>
  ) : (
    <div data-testid={testId} className="contents">
      {body}
    </div>
  );
}

/** Each slot's children, drawn, in the order the core gives. */
function useSlots(node: NodeRecord, context: TableContext): Readonly<Record<string, ReactNode>> {
  return useMemo(
    () =>
      Object.fromEntries(
        Object.entries(node.slots).map(([slot, ids]) => [
          slot,
          <Table.Provider key={slot} value={context}>
            {ids.map((id) => (
              <NodeView key={id} id={id} />
            ))}
          </Table.Provider>,
        ]),
      ),
    [node.slots, context],
  );
}

function ComponentNode({ node }: { readonly node: NodeRecord }): ReactNode {
  const { registry, dispatch } = useSession();
  const entry = node.key === undefined ? undefined : registry.get(node.key);
  const slots = useSlots(node, entry?.children ?? null);
  const on = useMemo(
    () => Object.fromEntries((node.events ?? []).map((event) => [event, () => dispatch(node.id, event)])),
    [node.events, node.id, dispatch],
  );
  const send = useCallback((name: string, payload?: unknown) => dispatch(node.id, name, payload), [dispatch, node.id]);
  if (entry === undefined) {
    // The core drew it ready for a key this build has no code for: the host's own placeholder.
    return <NodeStatus node={{ ...node, status: 'unsupported' }} />;
  }
  const rendered = (
    <entry.Component
      testId={node.testId}
      nodeId={node.id}
      props={node.props ?? {}}
      model={node.model}
      slots={slots}
      slotIds={node.slots}
      on={on}
      dispatch={send}
      pending={node.busy === true}
      a11y={node.a11y}
    />
  );
  if (entry.role !== undefined) return <Fit role={entry.role}>{rendered}</Fit>;
  return (
    <Fit>
      <div data-testid={node.testId} data-component={node.key} className="contents">
        {(node.report?.lines.length ?? 0) > 0 ? (
          <div className="flex min-w-0 flex-col gap-1">
            {rendered}
            {node.report?.lines.map((line) => (
              <p key={line} data-testid={`view-node-${node.id}-line`} className="text-muted-fg text-xs">
                {line}
              </p>
            ))}
            <FailureNotice node={node} />
          </div>
        ) : (
          <>
            {rendered}
            <FailureNotice node={node} />
          </>
        )}
      </div>
    </Fit>
  );
}

function DialogNode({ node, children }: { readonly node: NodeRecord; readonly children: ReactNode }): ReactNode {
  const { dispatch } = useSession();
  const t = useT();
  const viewport = useViewportSizeClass();
  const close = useCallback(() => dispatch(node.id, '$close'), [dispatch, node.id]);
  if (node.dialog?.presentation === 'drawer') {
    return (
      <Dialog
        open
        presentation="drawer"
        size={node.dialog.size ?? 'md'}
        sheet={viewport === 'compact'}
        testId={`${node.testId}-drawer`}
        onOpenChange={(open) => {
          if (!open) dispatch(node.id, '$close');
        }}
        title={node.dialog.title ?? t('blocks.view.dialog')}
      >
        <DrawerCloseContext.Provider value={close}>{children}</DrawerCloseContext.Provider>
      </Dialog>
    );
  }
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) dispatch(node.id, '$close');
      }}
      title={node.dialog?.title ?? t('blocks.view.dialog')}
    >
      {children}
    </Dialog>
  );
}

/** One node of the session's tree, by id. */
export function NodeView({ id }: { readonly id: string }): ReactNode {
  const node = useNode(id);
  if (node === undefined) return null;
  const content =
    node.status !== 'ready' ? (
      <Fit>
        <NodeStatus node={node} />
      </Fit>
    ) : node.kind === 'text' ? (
      <Fit>
        <span data-testid={node.testId} className="contents">
          {node.text}
        </span>
      </Fit>
    ) : (
      <NodeBoundary nodeId={node.id}>
        <ComponentNode node={node} />
      </NodeBoundary>
    );
  return node.dialog === undefined ? content : <DialogNode node={node}>{content}</DialogNode>;
}

function ControlErrors({ errors }: { readonly errors: readonly string[] }): ReactNode {
  const { dispatch } = useSession();
  const t = useT();
  return errors.map((name) => (
    <ErrorMessage
      key={name}
      testId={`view-control-${name}-error`}
      title={t('blocks.view.controlError')}
      onRetry={() => dispatch('$root', '$retry', { source: name })}
      retryLabel={t('blocks.view.retry')}
    />
  ));
}

/** Why the root drew no view: its error's code, and whether a retry may help. */
export interface RootFailure {
  readonly code: string | undefined;
  readonly retryable: boolean;
}

function RootView({
  loading,
  notFound,
  refused,
  failed,
}: {
  readonly loading?: ReactNode;
  readonly notFound?: ReactNode;
  readonly refused?: ReactNode;
  readonly failed?: ((failure: RootFailure) => ReactNode) | undefined;
}): ReactNode {
  const { dispatch } = useSession();
  const root = useNode('$root');
  if (root === undefined || root.status === 'pending') return loading ?? <ViewLoading />;
  if (root.status === 'error') {
    if (failed !== undefined) {
      return failed({ code: root.error?.code, retryable: root.error?.retryable === true });
    }
    if (root.error?.code === 'VIEW_NOT_FOUND') {
      return (
        notFound ?? (
          <>
            <ViewNotFound />
            {refused}
          </>
        )
      );
    }
    return (
      <>
        <ViewError {...(root.error?.retryable === true ? { onRetry: () => dispatch('$root', '$retry') } : {})} />
        {refused}
      </>
    );
  }
  const controlErrors = (root.model?.controlErrors as readonly string[] | undefined) ?? [];
  return (
    <div data-testid="view-runtime" className="contents">
      <ControlErrors errors={controlErrors} />
      {(root.slots.children ?? []).map((id) => (
        <NodeView key={id} id={id} />
      ))}
    </div>
  );
}

export interface CoreViewProps {
  /** What to open: a view by name, a manifest route, or one component (spec p2/46 PR 3 Q1). */
  readonly target: OpenTarget;
  readonly options?: OpenOptions | undefined;
  /** The compiled table plus what a host compiles in (the shell's blocks, a setup bundle's). */
  readonly registry?: ViewRegistry | undefined;
  /** Shown before the view paints, for a view that is a part of a page; default a page's skeleton. */
  readonly loading?: ReactNode;
  /** Shown in place of a view the caller cannot open; default the not-found page. */
  readonly notFound?: ReactNode;
  /** Shown under the default not-found page and the unavailable page (the shell's safe-mode link). */
  readonly refused?: ReactNode;
  /** A preview's action that did not run (`options.preview`, p2/35 R15). */
  readonly onInert?: ((action: string) => void) | undefined;
  /**
   * A list's state changed (kn-dev spec p8/34 R2): the host writes `query` into its address,
   * keeping what the list does not own. With it, the target's `query` is kept in step: a change the
   * core did not cause is sent to the session (R3).
   */
  readonly onQuery?: ((query: Readonly<Record<string, string>>, history?: RouteHistory) => void) | undefined;
  /**
   * The open session's store, for a host that reads across nodes (`null` once it closes), and its id,
   * for one that sends the session inputs of its own (`reportDefinition`, kn-dev spec p11/04 R20).
   */
  readonly onStore?: ((store: TreeStore | null, session: string | null) => void) | undefined;
  /** Drawn in place of every root failure (the setup chrome's fallback frame); `notFound` and `refused` then go unused. */
  readonly failed?: ((failure: RootFailure) => ReactNode) | undefined;
}

/**
 * Development only: says in the console why a session's root draws no view, each time its error
 * changes. It names what was opened, never a parameter or a definition: they may hold record values.
 */
function warnRootFailures(target: OpenTarget, store: TreeStore): void {
  const opened =
    'view' in target
      ? `view '${target.view}'`
      : 'route' in target
        ? `route '${target.route}'`
        : 'component' in target
          ? `component '${target.component.key}'`
          : (Object.keys(target).find((key) => key !== 'params') ?? 'view');
  let last: string | undefined;
  const check = (): void => {
    const root = store.node('$root');
    const code = root?.status === 'error' ? (root.error?.code ?? 'no code') : undefined;
    if (code !== undefined && code !== last) {
      const hint =
        code === 'VIEW_UNAVAILABLE'
          ? ': a read failed, or the realtime socket (/{slug}/ws/realtime) did not acknowledge the view in time'
          : '';
      console.warn(`@kn/blocks: ${opened} was not drawn, ${code}${hint}`);
    }
    last = code;
  };
  // The store ends with its session, and the listener with it.
  store.subscribe('$root', check);
  check();
}

/** The core's names of the size classes, as the Apple app maps them. */
const CORE_SIZES = { compact: 'compact', medium: 'regular', expanded: 'wide' } as const;

/**
 * Opens one session for `target` and draws it. A new target is a new session: mount it with a
 * `key` of the target, so the old tree never paints under the new one.
 */
export function CoreView({
  target,
  options,
  registry,
  loading,
  notFound,
  refused,
  onInert,
  onQuery,
  onStore,
  failed,
}: CoreViewProps): ReactNode {
  const runtime = useContext(CoreRuntimeContext);
  // Opened in an effect, so a remount (React's strict mode) opens a fresh session for the one it closed.
  const [opened, setOpened] = useState<{ readonly session: string; readonly store: TreeStore } | null>(null);
  const inert = useRef(onInert);
  inert.current = onInert;
  const storeListener = useRef(onStore);
  storeListener.current = onStore;
  const queryListener = useRef(onQuery);
  queryListener.current = onQuery;
  const query = 'query' in target ? target.query : undefined;
  const queryKey = JSON.stringify(query ?? {});
  // The core draws a report for the page's width (kn-dev spec p11/02 R38).
  const size = CORE_SIZES[useViewportSizeClass()];
  const told = useRef(size);
  // The address as the session last had it.
  const sent = useRef(queryKey);
  // biome-ignore lint/correctness/useExhaustiveDependencies: a new target is a new mount (the caller's key)
  useLayoutEffect(() => {
    if (runtime === null) return;
    sent.current = queryKey;
    told.current = size;
    const next = runtime.open(target, { sizeClass: size, ...options });
    if (import.meta.env.DEV) warnRootFailures(target, next.store);
    const stopQuery = runtime.onRouteQuery(next.session, (written, history) =>
      queryListener.current?.(written, history),
    );
    const stop = runtime.onInert(next.session, (action) => inert.current?.(action));
    setOpened(next);
    storeListener.current?.(next.store, next.session);
    return () => {
      storeListener.current?.(null, null);
      stop();
      stopQuery();
      runtime.close(next.session);
      setOpened(null);
    };
  }, [runtime]);
  useLayoutEffect(() => {
    if (runtime === null || opened === null || sent.current === queryKey) return;
    sent.current = queryKey;
    runtime.routeQuery(opened.session, JSON.parse(queryKey) as Record<string, string>);
  }, [runtime, opened, queryKey]);
  useLayoutEffect(() => {
    if (runtime === null || opened === null || told.current === size) return;
    told.current = size;
    runtime.resize(opened.session, size);
  }, [runtime, opened, size]);
  const session = useMemo<Session | null>(
    () =>
      opened === null || runtime === null
        ? null
        : {
            store: opened.store,
            registry: registry ?? defaultViewRegistry(),
            dispatch: (node, name, payload) => runtime.event(opened.session, node, name, payload),
          },
    [opened, registry, runtime],
  );
  // The core is still compiling (R57), or the session opens with the next commit.
  if (session === null) return loading ?? <ViewLoading />;
  return (
    <SessionContext.Provider value={session}>
      <ChildNodeContext.Provider value={NodeView}>
        <RootView loading={loading} notFound={notFound} refused={refused} failed={failed} />
      </ChildNodeContext.Provider>
    </SessionContext.Provider>
  );
}
