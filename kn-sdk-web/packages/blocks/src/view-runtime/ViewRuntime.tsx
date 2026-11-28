/**
 * The React half of the view runtime (spec p2/29). Mounted nodes read the controller; visibility
 * decides what mounts, and only a mounted node holds sources. Each component node has its own
 * error boundary, so a fault stays at that node.
 *
 * Mount it with an admitted view only. The host owns admission and the watch: it unmounts this
 * tree the moment authorization is uncertain.
 */
import type { FormulaEnvironment } from '@kn/formula';
import type { ApiClient, ViewDefinitionComponentNode, ViewDefinitionNode, ViewDefinitionTextNode } from '@kn/sdk';
import { ApiProvider, recordKeys, useApi } from '@kn/sdk/react';
import { Button, Dialog, ErrorMessage, Skeleton, Tabs, type ToastTone, toast, useT } from '@kn/ui';
import { useQueryClient } from '@tanstack/react-query';
import {
  Component,
  createContext,
  type ErrorInfo,
  type MouseEvent,
  type ReactNode,
  useCallback,
  useContext,
  useLayoutEffect,
  useMemo,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { BlocksProvider, useBlocks } from '../context.tsx';
import type { RecordFormControls } from '../RecordForm.tsx';
import { type SectionTab, type SectionTabRegister, SectionTabs } from '../record-page.tsx';
import type { SectionChild } from '../section-content.ts';
import { isUserToken } from '../userToken.ts';
import {
  compatible,
  contractProblems,
  isAuthoring,
  isBinding,
  sourceRefProblems,
  sourceRefs,
  stateRefProblems,
} from './check.ts';
import { deviceTimeZone, viewTimeZone } from './clock.ts';
import {
  type ActionFailure,
  type ActionFailureCode,
  type InertAction,
  type ToastSeverity,
  type ViewAdapters,
  type ViewConfirmPrompt,
  ViewController,
} from './controller.ts';
import { type FormulaLoader, loadSharedFormula } from './formula.ts';
import {
  createViewRegistry,
  type TableContext,
  type TableRole,
  type ViewRegistry,
  type ViewRegistryEntry,
} from './registry.tsx';
import type { AdmittedView } from './render.ts';
import { type SectionReader, sectionChildren } from './sections.ts';
import { ViewSourceContext, type ViewSourcePort } from './sourcePort.ts';
import { ViewStateContext, type ViewStatePort } from './statePort.ts';
import { isRecord, ownValue, type ValueSchema, valueProblem } from './values.ts';

/** Block drafts, kept by the host outside this tree (spec p2/41 → Setup views and the watch). */
export interface ViewDraftPort {
  read(nodeId: string): Readonly<Record<string, unknown>> | undefined;
  write(nodeId: string, values: Readonly<Record<string, unknown>>): void;
}

export interface ViewRuntimeProps {
  readonly view: AdmittedView;
  /** Path parameters and a target's literal parameters, read by `$route`. */
  readonly routeParams: Readonly<Record<string, string | boolean>>;
  /** Tenant and principal: a change clears everything before paint. */
  readonly principalKey: string;
  /** True under a route of area `setup`: only then does an `authoring` key resolve (spec p2/41; ops/ui-portability R6). */
  readonly setupRoute?: boolean | undefined;
  /** The text of a `$message` key. Absent or undefined renders the key, visibly. */
  readonly message?: ((key: string, values: Readonly<Record<string, unknown>>) => string | undefined) | undefined;
  readonly adapters?: ViewAdapters | undefined;
  readonly drafts?: ViewDraftPort | undefined;
  readonly registry?: ViewRegistry | undefined;
  readonly loadFormula?: FormulaLoader | undefined;
  readonly formulaEnvironment?: (() => FormulaEnvironment) | undefined;
  /** `calendar.week-start` (kn-dev spec p2/43 R8), 1–7; absent is Monday. */
  readonly weekStart?: number | undefined;
  /**
   * Preview (spec p2/35 R15): reads are the viewer's own, and nothing else leaves the page.
   * `navigate`, `submitForm` and `invoke` are inert, a block's own write is refused by its client,
   * and a link or a block's navigation stays here. Each one reports through `onInert`.
   */
  readonly preview?: ViewPreview | undefined;
}

export interface ViewPreview {
  onInert(action: InertAction): void;
}

/** A client that reads and refuses every write, so no block can mutate from a preview. */
function readOnlyClient(client: ApiClient, onInert: ViewPreview['onInert']): ApiClient {
  const refuse = (): Promise<never> => {
    onInert('submitForm');
    return Promise.reject(new Error('a preview does not write'));
  };
  return {
    slug: client.slug,
    get: client.get,
    getLink: client.getLink,
    post: refuse,
    patch: refuse,
    delete: refuse,
    // A module route call may write (spec p4/14 C15): a preview sends none.
    moduleRoute: refuse,
    // A download is audited and saves a file (kn-dev spec p6/12 C26): a preview sends none.
    download: refuse,
  };
}

/** Keeps a block's writes, navigation and links inside a preview. */
function PreviewScope({
  preview,
  children,
}: {
  readonly preview: ViewPreview;
  readonly children: ReactNode;
}): ReactNode {
  const client = useApi();
  const blocks = useBlocks();
  const inner = useMemo(() => readOnlyClient(client, preview.onInert), [client, preview]);
  const navigation = useMemo(
    () => ({
      ...blocks.navigation,
      navigate: () => preview.onInert('navigate'),
      openExternal: () => preview.onInert('navigate'),
    }),
    [blocks.navigation, preview],
  );
  const stayHere = (event: MouseEvent<HTMLDivElement>) => {
    if (event.target instanceof Element && event.target.closest('a[href]') !== null) {
      event.preventDefault();
      event.stopPropagation();
      preview.onInert('navigate');
    }
  };
  return (
    <ApiProvider client={inner}>
      <BlocksProvider {...blocks} navigation={navigation}>
        {/* A click bubbles from the link or button it belongs to: the keyboard path is that element. */}
        <div className="contents" onClickCapture={stayHere}>
          {children}
        </div>
      </BlocksProvider>
    </ApiProvider>
  );
}

const DEFAULT_REGISTRY = createViewRegistry();

const TONES: Readonly<Record<ToastSeverity, ToastTone>> = {
  info: 'neutral',
  success: 'success',
  warning: 'neutral',
  error: 'danger',
};

const FAILURE_MESSAGES: Readonly<Record<ActionFailureCode, string>> = {
  VIEW_STATE_INVALID: 'blocks.view.stateInvalid',
  VIEW_ACTION_FAILED: 'blocks.view.actionFailed',
  VIEW_ACTION_UNRESOLVED: 'blocks.view.actionUnresolved',
  VIEW_ADAPTER_UNAVAILABLE: 'blocks.view.adapterUnavailable',
};

function defaultEnvironment(): FormulaEnvironment {
  return { now: new Date().toISOString(), tz: viewTimeZone(null, deviceTimeZone()) };
}

function stringParams(params: Readonly<Record<string, string | boolean>>): Readonly<Record<string, string>> {
  return Object.fromEntries(Object.entries(params).map(([name, value]) => [name, String(value)]));
}

interface RuntimeContext {
  readonly controller: ViewController;
  readonly registry: ViewRegistry;
  readonly setupRoute: boolean;
  readonly drafts: ViewDraftPort | undefined;
  /** `<tenant>/<view>`: what a browser keeps per node (spec p2/34 R5). */
  readonly storagePrefix: string;
  /** The view's name: a user preference's key is `<view>/<node>` (ops/ui-portability R20). */
  readonly viewName: string;
}

const Runtime = createContext<RuntimeContext | null>(null);
const Table = createContext<TableContext>(null);

function useRuntime(): RuntimeContext {
  const value = useContext(Runtime);
  if (value === null) {
    throw new Error('useRuntime: no view above this node');
  }
  return value;
}

function useControllerVersion(controller: ViewController): void {
  useSyncExternalStore(controller.subscribe, controller.version, controller.version);
}

/** What a table's parent needs around a child that is not the part it expects. */
function Fit({ role, children }: { readonly role?: TableRole | undefined; readonly children: ReactNode }): ReactNode {
  const context = useContext(Table);
  if (context === null) {
    return children;
  }
  const inner = <Table.Provider value={null}>{children}</Table.Provider>;
  if (context === 'cells') {
    return role === 'cell' ? children : <td>{inner}</td>;
  }
  if (context === 'rows') {
    if (role === 'row') {
      return children;
    }
    return (
      <tr>
        <td>{inner}</td>
      </tr>
    );
  }
  if (role === 'section') {
    return children;
  }
  return (
    <tbody>
      <tr>
        <td>{inner}</td>
      </tr>
    </tbody>
  );
}

function NodePlaceholder({ testId, title }: { readonly testId: string; readonly title: string }): ReactNode {
  return <ErrorMessage testId={testId} title={title} />;
}

interface BoundaryProps {
  readonly nodeId: string;
  readonly children: ReactNode;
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
class NodeBoundary extends Component<BoundaryProps, { readonly failed: boolean }> {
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

function NodeList({ nodes }: { readonly nodes: readonly ViewDefinitionNode[] }): ReactNode {
  return nodes.map((node) => <NodeView key={node.id} node={node} />);
}

/** A failure's own copy (the tenant's text, else its fallback naming it), else its code's. */
function failureTitle(controller: ViewController, failure: ActionFailure, t: ReturnType<typeof useT>): string {
  const own = failure.message;
  if (own === undefined) {
    return t(FAILURE_MESSAGES[failure.code]);
  }
  return controller.message(own.key) ?? t(own.fallback, own.values);
}

function ActionFailureNotice({ nodeId }: { readonly nodeId: string }): ReactNode {
  const { controller } = useRuntime();
  const t = useT();
  const failure = controller.actionFailure(nodeId);
  if (failure === undefined) {
    return null;
  }
  return (
    <div data-code={failure.code}>
      <ErrorMessage testId={`view-node-${nodeId}-error`} title={failureTitle(controller, failure, t)}>
        <div className="flex gap-2">
          {failure.retryable ? (
            <Button variant="secondary" size="sm" onClick={() => void controller.retryAction(nodeId)}>
              {t('blocks.view.retry')}
            </Button>
          ) : null}
          <Button variant="ghost" size="sm" onClick={() => controller.dismissFailure(nodeId)}>
            {t('blocks.view.cancel')}
          </Button>
        </div>
      </ErrorMessage>
    </div>
  );
}

type PropsOutcome =
  | { readonly kind: 'props'; readonly props: Readonly<Record<string, unknown>> }
  | { readonly kind: 'pending' }
  | { readonly kind: 'error' };

/** A prop value with every binding its schema allows resolved; `undefined` for a missing one. */
function resolveValue(
  controller: ViewController,
  schema: ValueSchema,
  value: unknown,
): PropsOutcome | { value: unknown } {
  // A user token is a literal here: the component replaces it (kn-dev spec p3/12 D4).
  if (isUserToken(value)) {
    return { value };
  }
  if (isBinding(value)) {
    const result = controller.resolve(value);
    if (result.kind === 'value') {
      return { value: result.value };
    }
    if (result.kind === 'missing') {
      return { value: undefined };
    }
    return { kind: result.kind };
  }
  if (Array.isArray(value)) {
    const items: unknown[] = [];
    for (const item of value) {
      const resolved = resolveValue(controller, schema.items ?? {}, item);
      if (!('value' in resolved)) {
        return resolved;
      }
      items.push(resolved.value);
    }
    return { value: items };
  }
  if (isRecord(value)) {
    const members: Record<string, unknown> = {};
    for (const [name, member] of Object.entries(value)) {
      const inner = ownValue(schema.properties ?? {}, name) ?? schema.additionalProperties;
      const resolved = resolveValue(controller, isRecord(inner) ? (inner as ValueSchema) : {}, member);
      if (!('value' in resolved)) {
        return resolved;
      }
      if (resolved.value !== undefined) {
        members[name] = resolved.value;
      }
    }
    return { value: members };
  }
  return { value };
}

function resolveProps(
  controller: ViewController,
  entry: ViewRegistryEntry,
  node: ViewDefinitionComponentNode,
): PropsOutcome {
  const declared = entry.props.properties ?? {};
  const props: Record<string, unknown> = {};
  let pending = false;
  for (const [name, value] of Object.entries(node.props)) {
    // A deferred prop reaches the block as written: it resolves it itself (kn-dev spec p2/43 R26).
    if (entry.deferred?.includes(name) === true) {
      props[name] = value;
      continue;
    }
    const schema = declared[name] ?? {};
    const resolved = resolveValue(controller, schema, value);
    if (!('value' in resolved)) {
      if (resolved.kind === 'error') {
        return resolved;
      }
      pending = true;
      continue;
    }
    if (resolved.value === undefined) {
      continue;
    }
    // A bound value must satisfy the prop's own schema: a wrong type stays a node-local error.
    if (valueProblem(schema, resolved.value) !== null) {
      return { kind: 'error' };
    }
    props[name] = resolved.value;
  }
  if (pending) {
    return { kind: 'pending' };
  }
  return (entry.props.required ?? []).every((name) => Object.hasOwn(props, name))
    ? { kind: 'props', props }
    : { kind: 'error' };
}

function useHolds(controller: ViewController, sources: readonly string[]): void {
  const key = sources.join('\u0000');
  // biome-ignore lint/correctness/useExhaustiveDependencies: `key` stands for the list's contents
  useLayoutEffect(() => controller.hold(sources), [controller, key]);
}

function nodeFormControls(
  controller: ViewController,
  drafts: ViewDraftPort | undefined,
  nodeId: string,
): RecordFormControls {
  return {
    bindSubmit: (submit) => controller.bindForm(nodeId, submit),
    draft: drafts?.read(nodeId),
    ...(drafts === undefined ? {} : { onDraft: (values) => drafts.write(nodeId, values) }),
  };
}

// Nested sections in the record detail tabs slot describe a vertical group of peer tabs.
const GroupIds = createContext<ReadonlySet<string> | undefined>(undefined);

function RelatedGroup({ title, collapsed, children }: { title: string; collapsed: boolean; children: ReactNode }) {
  const [open, setOpen] = useState(!collapsed);
  const [tabs, setTabs] = useState<readonly SectionTab[]>([]);
  const [selected, select] = useState('');
  const register = useCallback<SectionTabRegister>((tab) => {
    setTabs((prior) => [...prior, tab]);
    return () => setTabs((prior) => prior.filter((entry) => entry.name !== tab.name));
  }, []);
  return (
    <section className="min-w-0 rounded-lg border border-border bg-surface">
      <h2>
        <button
          type="button"
          aria-expanded={open}
          onClick={() => setOpen(!open)}
          className="flex w-full items-center justify-between gap-2 px-4 py-3 text-left font-semibold hover:bg-muted"
        >
          {title}
          <span aria-hidden="true">{open ? '▾' : '▸'}</span>
        </button>
      </h2>
      {open && (
        <div className="min-w-0 px-4 pb-4">
          <Tabs
            wrap
            label={title}
            value={tabs.some((tab) => tab.name === selected) ? selected : (tabs[0]?.name ?? '')}
            onValueChange={select}
            tabs={tabs.map((tab) => ({ value: tab.name, label: tab.label }))}
          >
            <SectionTabs.Provider value={register}>{children}</SectionTabs.Provider>
          </Tabs>
        </div>
      )}
    </section>
  );
}

function isTabGroup(node: ViewDefinitionNode): boolean {
  if (node.kind !== 'component' || node.type !== 'kn.record-section') return false;
  const members = node.slots.children ?? [];
  return (
    members.length > 0 && members.every((child) => child.kind === 'component' && child.type === 'kn.record-section')
  );
}

/** The node's registry entry, when this host may render it here (known, compatible, not setup-only). */
function usableEntry(
  node: ViewDefinitionComponentNode,
  registry: ViewRegistry,
  setupRoute: boolean,
): ViewRegistryEntry | undefined {
  const entry = registry.get(node.type);
  return entry !== undefined && compatible(entry, node.componentVersion) && (!isAuthoring(entry) || setupRoute)
    ? entry
    : undefined;
}

/** The node's contract fails: it shows a node-local error in place of the component. */
function brokenNode(node: ViewDefinitionComponentNode, entry: ViewRegistryEntry, controller: ViewController): boolean {
  const raw = node as unknown as Record<string, unknown>;
  // An input whose entry is undeclared or of another type stays a node-local error (C17).
  return (
    contractProblems(raw, entry, '').length > 0 ||
    stateRefProblems(raw, entry, controller.definition.state, '').length > 0 ||
    sourceRefProblems(raw, entry, controller.definition.sources, '').length > 0
  );
}

/** The slots a block decides from as data (R18): a section's children, the detail's rail. */
const CONTENT_SLOTS: Readonly<Record<string, readonly string[]>> = {
  'kn.record-section': ['children'],
  'kn.record-detail': ['rail'],
};

function contentsOf(
  node: ViewDefinitionComponentNode,
  controller: ViewController,
  registry: ViewRegistry,
  setupRoute: boolean,
): Readonly<Record<string, readonly SectionChild[]>> | undefined {
  const names = CONTENT_SLOTS[node.type];
  if (names === undefined) {
    return undefined;
  }
  const reader: SectionReader = {
    visibility: (child) => controller.visibility(child),
    resolve: (value) => controller.resolve(value),
    renders: (child) => {
      if (child.kind !== 'component') return true;
      const entry = usableEntry(child, registry, setupRoute);
      return entry !== undefined && !brokenNode(child, entry, controller);
    },
  };
  return Object.fromEntries(names.map((name) => [name, sectionChildren(node.slots[name] ?? [], reader)]));
}

function ComponentView({ node }: { readonly node: ViewDefinitionComponentNode }): ReactNode {
  const groupIds = useContext(GroupIds);
  const { controller, registry, setupRoute, drafts, storagePrefix, viewName } = useRuntime();
  const t = useT();
  const testId = `view-node-${node.id}`;
  const entry = usableEntry(node, registry, setupRoute);
  const usable = entry !== undefined;
  const broken = useMemo(() => entry !== undefined && brokenNode(node, entry, controller), [entry, node, controller]);
  // A node that cannot render reads nothing; an `x-kn-source` prop holds the source it names.
  const held = useMemo(
    () =>
      entry !== undefined && !broken
        ? [
            ...new Set([
              ...controller.sourcesOf(node),
              ...sourceRefs(node as unknown as Record<string, unknown>, entry, controller.definition.sources),
            ]),
          ]
        : [],
    [broken, controller, node, entry],
  );
  useHolds(controller, held);
  const form = useMemo(() => nodeFormControls(controller, drafts, node.id), [controller, drafts, node.id]);
  if (!usable) {
    return (
      <Fit>
        <div data-testid={testId} className="contents">
          <NodePlaceholder testId={`${testId}-unsupported`} title={t('blocks.view.unsupported')} />
        </div>
      </Fit>
    );
  }
  const outcome: PropsOutcome = broken ? { kind: 'error' } : resolveProps(controller, entry, node);
  if (outcome.kind !== 'props') {
    return (
      <Fit>
        <div data-testid={testId} className="contents">
          {outcome.kind === 'pending' ? (
            <Skeleton testId={`${testId}-loading`} className="h-6 w-full" />
          ) : (
            <SourceFault node={node} testId={`${testId}-error`} />
          )}
        </div>
      </Fit>
    );
  }
  const slots = Object.fromEntries(
    entry.slots
      .filter((slot) => node.slots[slot.name] !== undefined)
      .map((slot) => [
        slot.name,
        <Table.Provider key={slot.name} value={entry.children ?? null}>
          <NodeList nodes={node.slots[slot.name] ?? []} />
        </Table.Provider>,
      ]),
  );
  if (node.type === 'kn.record-detail') {
    const tabs = node.slots.tabs ?? [];
    const groups = tabs.filter(isTabGroup);
    if (groups.length) {
      const flat = tabs.filter((child) => !isTabGroup(child));
      if (flat.length) slots.tabs = <NodeList nodes={flat} />;
      else delete slots.tabs;
      slots.relatedGroups = (
        <GroupIds.Provider value={new Set(groups.map((group) => group.id))}>
          <NodeList nodes={groups} />
        </GroupIds.Provider>
      );
    }
  }
  const on = Object.fromEntries(
    Object.keys(node.events).map((event) => [event, () => void controller.dispatch(node.id, event)]),
  );
  const contents = contentsOf(node, controller, registry, setupRoute);
  const pending = Object.keys(node.events).some((event) => controller.isPending(node.id, event));
  const rendered = groupIds?.has(node.id) ? (
    <RelatedGroup title={String(outcome.props.title)} collapsed={outcome.props.collapsed === true}>
      {slots.children}
    </RelatedGroup>
  ) : (
    <entry.Component
      testId={testId}
      nodeId={node.id}
      storageKey={`${storagePrefix}/${node.id}`}
      {...(contents === undefined ? {} : { contents, prefKey: `${viewName}/${node.id}` })}
      props={outcome.props}
      slots={slots}
      on={on}
      pending={pending}
      form={form}
    />
  );
  if (entry.role !== undefined) {
    return <Fit role={entry.role}>{rendered}</Fit>;
  }
  return (
    <Fit>
      <div data-testid={testId} data-component={node.type} className="contents">
        {rendered}
        <ActionFailureNotice nodeId={node.id} />
      </div>
    </Fit>
  );
}

/** A failed read behind a node: Retry repeats only that read. */
function SourceFault({ node, testId }: { readonly node: ViewDefinitionNode; readonly testId: string }): ReactNode {
  const { controller } = useRuntime();
  const t = useT();
  return (
    <ErrorMessage
      testId={testId}
      title={t('blocks.view.nodeError')}
      onRetry={() => {
        for (const name of controller.sourcesOf(node)) {
          controller.retrySource(name);
        }
      }}
      retryLabel={t('blocks.view.retry')}
    />
  );
}

function textOf(value: unknown): string {
  return typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean' ? String(value) : '';
}

function TextView({ node }: { readonly node: ViewDefinitionTextNode }): ReactNode {
  const { controller } = useRuntime();
  const testId = `view-node-${node.id}`;
  useHolds(controller, controller.sourcesOf(node));
  const value = controller.resolve(node.value);
  return (
    <Fit>
      <span data-testid={testId} className="contents">
        {value.kind === 'pending' ? <Skeleton testId={`${testId}-loading`} className="inline-block h-4 w-24" /> : null}
        {value.kind === 'error' ? <SourceFault node={node} testId={`${testId}-error`} /> : null}
        {value.kind === 'value' ? textOf(value.value) : null}
      </span>
    </Fit>
  );
}

function DialogNode({
  node,
  children,
}: {
  readonly node: ViewDefinitionNode;
  readonly children: ReactNode;
}): ReactNode {
  const { controller } = useRuntime();
  const t = useT();
  const title = node.kind === 'component' ? controller.resolve(node.props.title) : null;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) {
          controller.closeDialog(node.id);
        }
      }}
      title={title?.kind === 'value' && typeof title.value === 'string' ? title.value : t('blocks.view.dialog')}
    >
      {children}
    </Dialog>
  );
}

function NodeView({ node }: { readonly node: ViewDefinitionNode }): ReactNode {
  const { controller } = useRuntime();
  useControllerVersion(controller);
  const testId = `view-node-${node.id}`;
  const visibility = controller.visibility(node);
  if (visibility === 'hide') {
    return null;
  }
  if (visibility === 'error') {
    // Hidden, with a local diagnostic: a failed guard never shows its subtree.
    return (
      <Fit>
        <span hidden data-testid={`${testId}-error`} />
      </Fit>
    );
  }
  if (visibility === 'pending') {
    return (
      <Fit>
        <div data-testid={testId} className="contents">
          <Skeleton testId={`${testId}-loading`} className="h-6 w-full" />
        </div>
      </Fit>
    );
  }
  const content = (
    <NodeBoundary nodeId={node.id}>
      {node.kind === 'text' ? <TextView node={node} /> : <ComponentView node={node} />}
    </NodeBoundary>
  );
  if (!controller.isDialogTarget(node.id)) {
    return content;
  }
  return controller.dialogOpen(node.id) ? <DialogNode node={node}>{content}</DialogNode> : null;
}

function ControlErrors(): ReactNode {
  const { controller } = useRuntime();
  const t = useT();
  useControllerVersion(controller);
  return controller
    .failedControls()
    .map((name) => (
      <ErrorMessage
        key={name}
        testId={`view-control-${name}-error`}
        title={t('blocks.view.controlError')}
        onRetry={() => controller.retrySource(name)}
        retryLabel={t('blocks.view.retry')}
      />
    ));
}

interface Asked {
  readonly prompt: ViewConfirmPrompt;
  answer(yes: boolean): void;
}

/**
 * An adapter's question (spec p2/41 R19): the title and buttons are copy, the name is the server's
 * data in its own element, never inside a message. Escape and the close button cancel.
 */
function ConfirmPrompt({
  prompt,
  message,
  onAnswer,
}: {
  readonly prompt: ViewConfirmPrompt;
  readonly message: ViewRuntimeProps['message'];
  readonly onAnswer: (yes: boolean) => void;
}): ReactNode {
  const copy = (key: string): string => message?.(key, {}) ?? key;
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) {
          onAnswer(false);
        }
      }}
      title={copy(prompt.title)}
      testId={`${prompt.testId}-dialog`}
      footer={
        <>
          <Button variant="secondary" testId={`${prompt.testId}-cancel`} onClick={() => onAnswer(false)}>
            {copy(prompt.cancel)}
          </Button>
          <Button testId={`${prompt.testId}-confirm`} onClick={() => onAnswer(true)}>
            {copy(prompt.confirm)}
          </Button>
        </>
      }
    >
      <p data-testid={`${prompt.testId}-name`} className="m-0 font-medium">
        {prompt.name}
      </p>
    </Dialog>
  );
}

function MountedView(props: ViewRuntimeProps): ReactNode {
  const api = useApi();
  const { preview } = props;
  const [client] = useState(() => (preview === undefined ? api : readOnlyClient(api, preview.onInert)));
  const { navigation, moduleRoutes } = useBlocks();
  const queries = useQueryClient();
  const latest = useRef({ navigation, message: props.message, moduleRoutes });
  useLayoutEffect(() => {
    latest.current = { navigation, message: props.message, moduleRoutes };
  });
  const [asked, setAsked] = useState<Asked | null>(null);
  const live = useRef(true);
  const confirm = useRef((prompt: ViewConfirmPrompt): Promise<boolean> => {
    if (!live.current) {
      return Promise.resolve(false);
    }
    return new Promise<boolean>((resolve) => {
      setAsked((current) => {
        // One question at a time: a second one while the first is open is a no.
        if (current !== null) {
          resolve(false);
          return current;
        }
        return { prompt, answer: resolve };
      });
    });
  });
  const [controller] = useState(
    () =>
      new ViewController(props.view.definition, props.view.limits, stringParams(props.routeParams), {
        client,
        navigate: (route, params) => latest.current.navigation.navigate(route, params),
        toast: (message, severity) => toast(message, TONES[severity]),
        message: (key, values) => latest.current.message?.(key, values),
        loadFormula: props.loadFormula ?? loadSharedFormula,
        formulaEnvironment: props.formulaEnvironment ?? defaultEnvironment,
        weekStart: props.weekStart,
        stateInit: (type) => (props.registry ?? DEFAULT_REGISTRY).get(type)?.stateInit,
        adapters: props.adapters,
        confirm: (prompt) => confirm.current(prompt),
        // Every record read under this tenant: a module's call may have changed any of them.
        reread: () => void queries.invalidateQueries({ queryKey: [...recordKeys.all(client.slug), 'records'] }),
        inert: preview?.onInert,
        moduleRoutes: () => latest.current.moduleRoutes,
      }),
  );
  useLayoutEffect(() => {
    controller.start();
    live.current = true;
    return () => {
      live.current = false;
      controller.stop();
    };
  }, [controller]);
  // A question left open when the view goes away is a no.
  useLayoutEffect(() => () => asked?.answer(false), [asked]);
  useLayoutEffect(() => {
    controller.setRoute(stringParams(props.routeParams));
  }, [controller, props.routeParams]);
  const context = useMemo(
    () => ({
      controller,
      registry: props.registry ?? DEFAULT_REGISTRY,
      setupRoute: props.setupRoute === true,
      drafts: props.drafts,
      storagePrefix: `${props.view.tenantId}/${props.view.name}`,
      viewName: props.view.name,
    }),
    [controller, props.registry, props.setupRoute, props.drafts, props.view.tenantId, props.view.name],
  );
  const statePort = useMemo<ViewStatePort>(
    () => ({
      subscribe: controller.subscribe,
      version: controller.version,
      value: (name) => controller.stateValue(name),
      schema: (name) => controller.stateSchema(name),
      write: (name, value) => controller.writeState(name, value),
      writeAll: (values) => controller.writeStates(values),
      refresh: (names) => controller.refreshState(names),
      clock: () => controller.clock(),
    }),
    [controller],
  );
  const sourcePort = useMemo<ViewSourcePort>(
    () => ({
      subscribe: controller.subscribe,
      version: controller.version,
      status: (name) => controller.sourceStatus(name),
      error: (name) => controller.sourceError(name),
      paging: (name) => controller.sourcePaging(name),
      loadMore: (name) => controller.loadMore(name),
      retry: (name) => controller.retrySource(name),
      reread: () => controller.reread(),
      resolve: (value) => controller.resolve(value),
    }),
    [controller],
  );
  const tree = (
    <Runtime.Provider value={context}>
      <ViewStateContext.Provider value={statePort}>
        <ViewSourceContext.Provider value={sourcePort}>
          <div data-testid="view-runtime" className="contents">
            <ControlErrors />
            <NodeList nodes={props.view.definition.nodes} />
            {asked === null ? null : (
              <ConfirmPrompt
                prompt={asked.prompt}
                message={props.message}
                onAnswer={(yes) => {
                  setAsked(null);
                  asked.answer(yes);
                }}
              />
            )}
          </div>
        </ViewSourceContext.Provider>
      </ViewStateContext.Provider>
    </Runtime.Provider>
  );
  return preview === undefined ? tree : <PreviewScope preview={preview}>{tree}</PreviewScope>;
}

/**
 * Renders one admitted view. A new principal, tenant or definition mounts a new controller in the
 * same commit, so the old tree, state and data never paint under the new identity.
 */
export function ViewRuntime(props: ViewRuntimeProps): ReactNode {
  return (
    <MountedView key={`${props.principalKey}\u0000${props.view.name}\u0000${props.view.contentHash}`} {...props} />
  );
}
