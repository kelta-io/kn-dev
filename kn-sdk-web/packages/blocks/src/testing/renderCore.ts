/**
 * A test-only TS stand-in for the shared UI core (kn-dev spec p2/46 §7 PR 1): today's
 * `ViewController`, driven headless, its ports turned into the core's effects and its state
 * projected into a `render-tree.v1` tree by `toRenderTree`. It exists so the render fixtures in
 * kn-protocol `ui/conformance/render/` describe what the web does today, before the Rust core
 * replaces it; it is deleted with the controller (§7 PR 3).
 *
 * What it adds around the controller is what kn-shell's view gate and `ViewRuntime.tsx` do for an
 * app view: the watch (`view.subscribe`, the ack, then the render read), admission, the holds of
 * mounted nodes, dialogs, failures and the control errors. Formatting, block-internal reads and the
 * per-key models other than the view inputs' are the Rust core's (fixtures marked `runners: core`).
 */
import {
  type ApiClient,
  ApiError,
  type ApiResponse,
  type ViewDefinition,
  type ViewDefinitionComponentNode,
  type ViewDefinitionNode,
} from '@kn/sdk';
import { isUserToken } from '../userToken.ts';
import {
  compatible,
  contractProblems,
  isAuthoring,
  isBinding,
  isControl,
  sourceRefProblems,
  sourceRefs,
  stateRefProblems,
  type ViewComponentContract,
} from '../view-runtime/check.ts';
import { viewTimeZone } from '../view-runtime/clock.ts';
import {
  type ViewAdapter,
  type ViewAdapterContext,
  type ViewAdapters,
  type ViewConfirmPrompt,
  ViewController,
} from '../view-runtime/controller.ts';
import { createFlowAdapter } from '../view-runtime/flow.ts';
import { createModuleAdapter } from '../view-runtime/module.ts';
import { type AdmittedView, admittedView } from '../view-runtime/render.ts';
import { isRecord, ownValue, type ValueSchema, valueProblem } from '../view-runtime/values.ts';

// ---- the contract's shapes ------------------------------------------------------------------

export type Json = null | boolean | number | string | Json[] | { [key: string]: Json };
export type JsonObject = { [key: string]: Json };

export interface CatalogEntry extends ViewComponentContract {
  readonly key: string;
  readonly version: string;
  readonly bundle: 'setup' | null;
  readonly surface: 'runtime' | 'authoring' | null;
  readonly renderers: readonly string[] | null;
  readonly stateInit?: string;
  readonly props: ValueSchema;
  readonly slots: readonly { readonly name: string; readonly multiple: boolean }[];
  readonly events: readonly string[];
  readonly a11y: { readonly pattern: string; readonly labelFrom?: string; readonly valueFrom?: string };
}

export interface FixtureManifest {
  readonly messages?: Readonly<Record<string, string>>;
  readonly moduleRoutes?: readonly JsonObject[];
  readonly routes?: readonly JsonObject[];
  readonly adapters?: {
    readonly module?: boolean;
    readonly flow?: readonly string[];
    readonly service?: readonly string[];
  };
}

export interface HostContext {
  readonly now: string;
  readonly timeZone: string;
  readonly locale: string;
  readonly weekStart?: number;
  readonly renderer: string;
  readonly capabilities?: readonly string[];
  readonly slug?: string;
}

export interface CoreOutput {
  readonly patches: JsonObject[];
  readonly effects: JsonObject[];
}

/** The runtime events a renderer may send to any node they apply to. */
export const RUNTIME_EVENTS = ['$retry', '$dismiss', '$close'] as const;

/** `ui.core.request-timeout-ms`'s default (R13): a read that is not a view source's. */
export const REQUEST_TIMEOUT_MS = 30_000;
/** kn-shell's `ACK_TIMEOUT_MS`: an app view waits this long for its watch's ack. */
export const ACK_TIMEOUT_MS = 5_000;
/** The keys whose `change` event writes the view state entry their `state` prop names. */
const STATE_INPUTS = new Set(['kn.text-input', 'kn.choice-input', 'kn.record-input']);
/** The slots a block decides from as data (ViewRuntime's `CONTENT_SLOTS`). */
const ROOT = '$root';

/** A UUID-shaped id from a counter (R19, R40): unique in the core, never random. */
export function counterUuid(counter: number): string {
  return `00000000-0000-4000-8000-${counter.toString(16).padStart(12, '0')}`;
}

// ---- the projection -------------------------------------------------------------------------

interface Registry {
  readonly entries: ReadonlyMap<string, CatalogEntry>;
  readonly renderer: string;
}

interface ProjectionContext {
  readonly controller: ViewController;
  readonly registry: Registry;
  readonly setupRoute: boolean;
}

export interface Projection {
  /** The top-level nodes, as `$root`'s `children`. */
  readonly children: JsonObject[];
  /** What each mounted node holds: its consumer sources, by node id. */
  readonly holds: ReadonlyMap<string, readonly string[]>;
}

function usableEntry(node: ViewDefinitionComponentNode, context: ProjectionContext): CatalogEntry | undefined {
  const entry = context.registry.entries.get(node.type);
  if (entry === undefined || !compatible(entry, node.componentVersion)) {
    return undefined;
  }
  if (isAuthoring(entry) && !context.setupRoute) {
    return undefined;
  }
  // R26: a key whose renderers lack the session's renderer is unsupported.
  if (entry.renderers !== null && !entry.renderers.includes(context.registry.renderer)) {
    return undefined;
  }
  return entry;
}

function brokenNode(node: ViewDefinitionComponentNode, entry: CatalogEntry, controller: ViewController): boolean {
  const raw = node as unknown as Record<string, unknown>;
  return (
    contractProblems(raw, entry, '').length > 0 ||
    stateRefProblems(raw, entry, controller.definition.state, '').length > 0 ||
    sourceRefProblems(raw, entry, controller.definition.sources, '').length > 0
  );
}

type Outcome =
  | { readonly kind: 'props'; readonly props: JsonObject }
  | { readonly kind: 'pending' }
  | { readonly kind: 'error'; readonly reason: 'binding' | 'invalid' };

type ValueOutcome = { readonly value: unknown } | { readonly kind: 'pending' } | { readonly kind: 'error' };

/** `ViewRuntime.tsx`'s `resolveValue`: every binding a prop schema allows, resolved. */
function resolveValue(controller: ViewController, schema: ValueSchema, value: unknown): ValueOutcome {
  if (isUserToken(value)) {
    return { value };
  }
  if (isBinding(value)) {
    const result = controller.resolve(value);
    if (result.kind === 'value') return { value: result.value };
    if (result.kind === 'missing') return { value: undefined };
    return { kind: result.kind };
  }
  if (Array.isArray(value)) {
    const items: unknown[] = [];
    for (const item of value) {
      const resolved = resolveValue(controller, schema.items ?? {}, item);
      if (!('value' in resolved)) return resolved;
      items.push(resolved.value);
    }
    return { value: items };
  }
  if (isRecord(value)) {
    const members: Record<string, unknown> = {};
    for (const [name, member] of Object.entries(value)) {
      const inner = ownValue(schema.properties ?? {}, name) ?? schema.additionalProperties;
      const resolved = resolveValue(controller, isRecord(inner) ? (inner as ValueSchema) : {}, member);
      if (!('value' in resolved)) return resolved;
      if (resolved.value !== undefined) members[name] = resolved.value;
    }
    return { value: members };
  }
  return { value };
}

/** `ViewRuntime.tsx`'s `resolveProps`, telling a failed binding from an invalid value. */
function resolveProps(
  controller: ViewController,
  entry: CatalogEntry & { deferred?: readonly string[] },
  node: ViewDefinitionComponentNode,
): Outcome {
  const declared = entry.props.properties ?? {};
  const props: JsonObject = {};
  let pending = false;
  for (const [name, value] of Object.entries(node.props)) {
    // A deferred prop (kn.stat's `compare`) is the core's to resolve into the model (R24).
    if (DEFERRED[entry.key]?.includes(name) === true) {
      continue;
    }
    const schema = (declared as Record<string, ValueSchema>)[name] ?? {};
    const resolved = resolveValue(controller, schema, value);
    if (!('value' in resolved)) {
      if (resolved.kind === 'error') return { kind: 'error', reason: 'binding' };
      pending = true;
      continue;
    }
    if (resolved.value === undefined) continue;
    if (valueProblem(schema, resolved.value) !== null) return { kind: 'error', reason: 'invalid' };
    props[name] = resolved.value as Json;
  }
  if (pending) return { kind: 'pending' };
  return (entry.props.required ?? []).every((name) => Object.hasOwn(props, name))
    ? { kind: 'props', props }
    : { kind: 'error', reason: 'invalid' };
}

/** The registry's `deferred` props. */
const DEFERRED: Readonly<Record<string, readonly string[]>> = { 'kn.stat': ['compare'] };

/** A source read that failed with `403` (the controller keeps it private). */
function denied(controller: ViewController, sources: readonly string[]): boolean {
  const internal = controller as unknown as { readOf(name: string): { denied: boolean; status: string } | undefined };
  return sources.some((name) => {
    const read = internal.readOf(name);
    return read?.status === 'error' && read.denied;
  });
}

function sourceError(controller: ViewController, node: ViewDefinitionNode): JsonObject {
  const sources = controller.sourcesOf(node);
  return { code: denied(controller, sources) ? 'VIEW_SOURCE_DENIED' : 'VIEW_SOURCE_FAILED', retryable: true };
}

function isTabGroup(node: ViewDefinitionNode): boolean {
  if (node.kind !== 'component' || node.type !== 'kn.record-section') return false;
  const members = node.slots.children ?? [];
  return (
    members.length > 0 && members.every((child) => child.kind === 'component' && child.type === 'kn.record-section')
  );
}

function textOf(value: unknown): string {
  return typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean' ? String(value) : '';
}

function bare(node: ViewDefinitionNode, status: string, error?: JsonObject, role = 'none'): JsonObject {
  const testId = `view-node-${node.id}`;
  if (node.kind === 'text') {
    return { id: node.id, kind: 'text', status, ...(error === undefined ? {} : { error }), text: '', testId };
  }
  return {
    id: node.id,
    kind: 'component',
    key: node.type,
    version: node.componentVersion,
    status,
    ...(error === undefined ? {} : { error }),
    props: {},
    slots: {},
    events: Object.keys(node.events).sort(),
    busy: false,
    a11y: role === 'unsupported' ? { role, label: node.type, traits: [] } : { role, traits: [] },
    testId,
  };
}

/** The node's model (R25) for the keys this projection derives: a view input's current value. */
function modelOf(
  node: ViewDefinitionComponentNode,
  props: JsonObject,
  controller: ViewController,
): JsonObject | undefined {
  if (STATE_INPUTS.has(node.type) && typeof props.state === 'string') {
    const value = controller.stateValue(props.state);
    return { value: value === undefined ? null : (value as Json) };
  }
  return undefined;
}

function componentNode(
  node: ViewDefinitionComponentNode,
  context: ProjectionContext,
  holds: Map<string, readonly string[]>,
): JsonObject {
  const { controller } = context;
  const entry = usableEntry(node, context);
  if (entry === undefined) {
    return bare(node, 'unsupported', undefined, 'unsupported');
  }
  const broken = brokenNode(node, entry, controller);
  if (!broken) {
    const held = [
      ...new Set([
        ...controller.sourcesOf(node),
        ...sourceRefs(node as unknown as Record<string, unknown>, entry, controller.definition.sources),
      ]),
    ];
    if (held.length > 0) holds.set(node.id, held);
  }
  const outcome: Outcome = broken ? { kind: 'error', reason: 'invalid' } : resolveProps(controller, entry, node);
  const shaped = bare(node, 'pending', undefined, entry.a11y.pattern);
  if (outcome.kind === 'pending') {
    return shaped;
  }
  if (outcome.kind === 'error') {
    return {
      ...shaped,
      status: 'error',
      error:
        outcome.reason === 'invalid' ? { code: 'VIEW_PROPS_INVALID', retryable: true } : sourceError(controller, node),
      props: {},
    };
  }
  const slots: JsonObject = {};
  for (const slot of entry.slots) {
    const children = node.slots[slot.name];
    if (children !== undefined) {
      slots[slot.name] = nodeList(children, context, holds);
    }
  }
  const failure = controller.actionFailure(node.id);
  const model = modelOf(node, outcome.props, controller);
  const groups =
    node.type === 'kn.record-detail' ? (node.slots.tabs ?? []).filter(isTabGroup).map((group) => group.id) : [];
  const label = labelOf(entry, outcome.props);
  const result: JsonObject = {
    id: node.id,
    kind: 'component',
    key: node.type,
    version: node.componentVersion,
    status: 'ready',
    props: outcome.props,
    ...(model === undefined && groups.length === 0
      ? {}
      : { model: { ...(model ?? {}), ...(groups.length > 0 ? { groups } : {}) } }),
    slots,
    events: Object.keys(node.events).sort(),
    busy: Object.keys(node.events).some((event) => controller.isPending(node.id, event)),
    ...(failure === undefined ? {} : { failure: failureOf(failure, controller) }),
    a11y: { role: entry.a11y.pattern, ...(label === undefined ? {} : { label }), traits: [] },
    testId: `view-node-${node.id}`,
  };
  return result;
}

function labelOf(entry: CatalogEntry, props: JsonObject): string | undefined {
  for (const name of [entry.a11y.labelFrom ?? 'label', 'title']) {
    const value = props[name];
    if (typeof value === 'string') return value;
  }
  return undefined;
}

function failureOf(
  failure: NonNullable<ReturnType<ViewController['actionFailure']>>,
  controller: ViewController,
): JsonObject {
  const own = failure.message;
  if (own === undefined) {
    return { code: failure.code, retryable: failure.retryable };
  }
  const text = controller.message(own.key);
  return {
    code: failure.code,
    retryable: failure.retryable,
    message: {
      key: own.key,
      ...(text === undefined ? {} : { text }),
      fallback: own.fallback,
      values: { ...own.values },
    },
  };
}

function textNode(
  node: Extract<ViewDefinitionNode, { kind: 'text' }>,
  context: ProjectionContext,
  holds: Map<string, readonly string[]>,
): JsonObject {
  const { controller } = context;
  const held = controller.sourcesOf(node);
  if (held.length > 0) holds.set(node.id, held);
  const value = controller.resolve(node.value);
  if (value.kind === 'pending') return bare(node, 'pending');
  if (value.kind === 'error') return bare(node, 'error', sourceError(controller, node));
  return {
    id: node.id,
    kind: 'text',
    status: 'ready',
    text: value.kind === 'value' ? textOf(value.value) : '',
    testId: `view-node-${node.id}`,
  };
}

/** `ViewRuntime.tsx`'s `NodeView`: visibility first, then a dialog target's open state. */
function nodeOf(
  node: ViewDefinitionNode,
  context: ProjectionContext,
  holds: Map<string, readonly string[]>,
): JsonObject | null {
  const { controller } = context;
  const visibility = controller.visibility(node);
  if (visibility === 'hide') return null;
  if (visibility === 'error') return bare(node, 'error', { code: 'VIEW_VISIBILITY_FAILED', retryable: false });
  if (visibility === 'pending') {
    const role = node.kind === 'component' ? context.registry.entries.get(node.type)?.a11y.pattern : undefined;
    return bare(node, 'pending', undefined, role ?? 'none');
  }
  const dialogTarget = controller.isDialogTarget(node.id);
  if (dialogTarget && !controller.dialogOpen(node.id)) return null;
  const shaped = node.kind === 'text' ? textNode(node, context, holds) : componentNode(node, context, holds);
  if (dialogTarget) {
    const title = node.kind === 'component' ? controller.resolve(node.props.title) : null;
    const text = title?.kind === 'value' && typeof title.value === 'string' ? title.value : null;
    return withDialog(shaped, text);
  }
  return shaped;
}

/** `dialog` sits just before `a11y` (component) or `testId` (text): the schema's member order. */
function withDialog(node: JsonObject, title: string | null): JsonObject {
  const out: JsonObject = {};
  for (const [name, value] of Object.entries(node)) {
    if (name === (node.kind === 'text' ? 'testId' : 'a11y')) out.dialog = { title };
    out[name] = value;
  }
  return out;
}

function nodeList(
  nodes: readonly ViewDefinitionNode[],
  context: ProjectionContext,
  holds: Map<string, readonly string[]>,
): JsonObject[] {
  return nodes.flatMap((node) => {
    const shaped = nodeOf(node, context, holds);
    return shaped === null ? [] : [shaped];
  });
}

/** `toRenderTree(controller)` (spec p2/46 §7 PR 1): the mounted view as render-tree nodes. */
export function toRenderTree(controller: ViewController, registry: Registry, setupRoute: boolean): Projection {
  const holds = new Map<string, readonly string[]>();
  const children = nodeList(controller.definition.nodes, { controller, registry, setupRoute }, holds);
  return { children, holds };
}

// ---- the diff (render-patch.v1's rule) ------------------------------------------------------

const pointer = (segment: string | number): string => `/${String(segment).replaceAll('~', '~0').replaceAll('/', '~1')}`;

function equal(a: unknown, b: unknown): boolean {
  return JSON.stringify(canonicalJson(a)) === JSON.stringify(canonicalJson(b));
}

function canonicalJson(value: unknown): unknown {
  if (Array.isArray(value)) return value.map(canonicalJson);
  if (isRecord(value)) {
    return Object.fromEntries(
      Object.keys(value)
        .sort()
        .map((key) => [key, canonicalJson(value[key])]),
    );
  }
  return value;
}

/** Value ops for one member, RFC 6902 inside the node. */
function diffValue(id: string, path: string, before: Json, after: Json, ops: JsonObject[]): void {
  if (equal(before, after)) return;
  if (Array.isArray(before) && Array.isArray(after)) {
    if (after.length > before.length && before.every((item, index) => equal(item, after[index]))) {
      for (const item of after.slice(before.length)) ops.push({ op: 'add', id, path: `${path}/-`, value: item });
      return;
    }
    if (after.length === before.length) {
      after.forEach((item, index) => {
        diffValue(id, `${path}${pointer(index)}`, before[index] as Json, item, ops);
      });
      return;
    }
    ops.push({ op: 'replace', id, path, value: after });
    return;
  }
  if (isRecord(before) && isRecord(after) && !Array.isArray(before) && !Array.isArray(after)) {
    diffMembers(id, path, before as JsonObject, after as JsonObject, ops, []);
    return;
  }
  ops.push({ op: 'replace', id, path, value: after });
}

function diffMembers(
  id: string,
  path: string,
  before: JsonObject,
  after: JsonObject,
  ops: JsonObject[],
  skip: readonly string[],
): void {
  const names = [...new Set([...Object.keys(before), ...Object.keys(after)])]
    .filter((name) => !skip.includes(name))
    .sort();
  for (const name of names) {
    const inBefore = Object.hasOwn(before, name);
    const inAfter = Object.hasOwn(after, name);
    if (inBefore && !inAfter) ops.push({ op: 'remove', id, path: `${path}${pointer(name)}` });
    else if (!inBefore && inAfter)
      ops.push({ op: 'add', id, path: `${path}${pointer(name)}`, value: after[name] as Json });
    else diffValue(id, `${path}${pointer(name)}`, before[name] as Json, after[name] as Json, ops);
  }
}

/** The ops that turn `before` into `after`, two nodes with one id. */
export function diffNode(before: JsonObject, after: JsonObject, ops: JsonObject[]): void {
  const id = after.id as string;
  if (before.kind !== after.kind || before.key !== after.key) {
    ops.push({ op: 'replace', id, node: after });
    return;
  }
  diffMembers(id, '', before, after, ops, ['slots']);
  const oldSlots = (before.slots ?? {}) as Record<string, JsonObject[]>;
  const newSlots = (after.slots ?? {}) as Record<string, JsonObject[]>;
  const names = [...new Set([...Object.keys(oldSlots), ...Object.keys(newSlots)])].sort();
  for (const slot of names) {
    const old = oldSlots[slot] ?? [];
    const next = newSlots[slot] ?? [];
    const kept = new Set(next.map((node) => node.id));
    const current: JsonObject[] = [];
    for (const child of old) {
      if (kept.has(child.id)) current.push(child);
      else ops.push({ op: 'remove', id: child.id as string });
    }
    next.forEach((child, index) => {
      const at = current.findIndex((node) => node.id === child.id);
      if (at === index) {
        diffNode(current[index] as JsonObject, child, ops);
      } else if (at !== -1) {
        const [moved] = current.splice(at, 1);
        current.splice(index, 0, moved as JsonObject);
        ops.push({ op: 'move', id: child.id as string, parent: id, slot, index });
        diffNode(moved as JsonObject, child, ops);
      } else {
        current.splice(index, 0, child);
        ops.push({ op: 'insert', parent: id, slot, index, node: child });
      }
    });
  }
}

/** Applies a patch's ops to a tree, as a renderer's store does. */
export function applyPatch(tree: JsonObject, patch: JsonObject): JsonObject {
  let doc = structuredClone(tree);
  for (const op of patch.ops as JsonObject[]) {
    if (op.op === 'replace' && op.id === ROOT && op.node !== undefined) {
      doc = {
        contractVersion: 1,
        session: patch.session as string,
        generation: patch.generation as string,
        view: (patch.view ?? doc.view) as Json,
        root: structuredClone(op.node),
      };
      continue;
    }
    applyOp(doc.root as JsonObject, op);
  }
  doc.generation = patch.generation as string;
  return doc;
}

function find(
  node: JsonObject,
  id: string,
): { node: JsonObject; parent: JsonObject | null; slot: string | null } | null {
  if (node.id === id) return { node, parent: null, slot: null };
  for (const [slot, children] of Object.entries((node.slots ?? {}) as Record<string, JsonObject[]>)) {
    for (const child of children) {
      if (child.id === id) return { node: child, parent: node, slot };
      const deeper = find(child, id);
      if (deeper !== null) return deeper;
    }
  }
  return null;
}

function applyOp(root: JsonObject, op: JsonObject): void {
  if (op.op === 'insert') {
    const parent = find(root, op.parent as string)?.node as JsonObject;
    const slots = parent.slots as Record<string, JsonObject[]>;
    slots[op.slot as string] ??= [];
    (slots[op.slot as string] as JsonObject[]).splice(op.index as number, 0, structuredClone(op.node) as JsonObject);
    return;
  }
  if ((op.op === 'remove' || op.op === 'move') && op.path === undefined) {
    const found = find(root, op.id as string);
    if (found?.parent == null || found.slot === null) throw new Error(`no node ${String(op.id)}`);
    const list = (found.parent.slots as Record<string, JsonObject[]>)[found.slot] as JsonObject[];
    list.splice(list.indexOf(found.node), 1);
    if (op.op === 'move') {
      const parent = find(root, op.parent as string)?.node as JsonObject;
      const slots = parent.slots as Record<string, JsonObject[]>;
      slots[op.slot as string] ??= [];
      (slots[op.slot as string] as JsonObject[]).splice(op.index as number, 0, found.node);
    }
    return;
  }
  if (op.op === 'replace' && op.path === undefined) {
    const found = find(root, op.id as string);
    if (found?.parent == null || found.slot === null) throw new Error(`no node ${String(op.id)}`);
    const list = (found.parent.slots as Record<string, JsonObject[]>)[found.slot] as JsonObject[];
    list[list.indexOf(found.node)] = structuredClone(op.node) as JsonObject;
    return;
  }
  const target = find(root, op.id as string)?.node;
  if (target === undefined) throw new Error(`no node ${String(op.id)}`);
  const segments = (op.path as string)
    .split('/')
    .slice(1)
    .map((s) => s.replaceAll('~1', '/').replaceAll('~0', '~'));
  let parent: Json = target;
  for (const segment of segments.slice(0, -1)) {
    parent = (Array.isArray(parent) ? parent[Number(segment)] : (parent as JsonObject)[segment]) as Json;
  }
  const last = segments.at(-1) as string;
  if (Array.isArray(parent)) {
    if (op.op === 'add') {
      if (last === '-') parent.push(structuredClone(op.value) as Json);
      else parent.splice(Number(last), 0, structuredClone(op.value) as Json);
    } else if (op.op === 'remove') parent.splice(Number(last), 1);
    else parent[Number(last)] = structuredClone(op.value) as Json;
  } else {
    const object = parent as JsonObject;
    if (op.op === 'remove') delete object[last];
    else object[last] = structuredClone(op.value) as Json;
  }
}

// ---- the host side: effects --------------------------------------------------------------

interface Pending {
  readonly session: string | null;
  readonly kind: 'http' | 'confirm' | 'timer';
  resolve(result: JsonObject): void;
  reject(error: unknown): void;
  /** The guard timer of an http effect (R13). */
  readonly timer?: string;
  /** The http effect a guard timer guards. */
  readonly guards?: string;
}

const abortError = (): Error => Object.assign(new Error('aborted'), { name: 'AbortError' });

type Phase = 'watching' | 'reading' | 'open' | 'not-found' | 'error';

interface Session {
  readonly id: string;
  readonly view: string;
  readonly params: Readonly<Record<string, string>>;
  readonly setup: boolean;
  readonly preview: boolean;
  generation: number;
  phase: Phase;
  subscriptionId: string | null;
  acked: boolean;
  ackTimer: string | null;
  renderRead: string | null;
  admitted: AdmittedView | null;
  controller: ViewController | null;
  shown: boolean;
  holds: Map<string, { readonly names: string; readonly release: () => void }>;
  /** The last tree the host was sent. */
  tree: JsonObject;
}

export interface RenderCoreOptions {
  readonly catalog: readonly CatalogEntry[];
  readonly manifest: FixtureManifest;
  readonly context: HostContext;
}

/**
 * The stand-in core: `handle(input)` answers the patches and effects the shared core must. It is
 * async because today's controller is: every call settles the controller before it answers.
 */
export class RenderCore {
  private readonly registry: Registry;
  private readonly sessions = new Map<string, Session>();
  private readonly pending = new Map<string, Pending>();
  private effects: JsonObject[] = [];
  private nextEffect = 0;
  private nextSession = 0;
  private nextUuid = 0;
  private now: string;
  private confirmOpen = false;

  constructor(private readonly options: RenderCoreOptions) {
    this.registry = {
      entries: new Map(options.catalog.map((entry) => [entry.key, entry])),
      renderer: options.context.renderer,
    };
    this.now = options.context.now;
  }

  /** The counter-derived UUID the core uses for subscriptions and idempotency keys. */
  uuid(): string {
    this.nextUuid += 1;
    return counterUuid(this.nextUuid);
  }

  async handle(input: JsonObject, now?: string): Promise<CoreOutput> {
    this.now = now ?? this.options.context.now;
    this.effects = [];
    const before = new Map([...this.sessions].map(([id, session]) => [id, session.tree]));
    const generations = new Map([...this.sessions].map(([id, session]) => [id, session.generation]));
    const restore = stubGlobals(() => this.uuid());
    try {
      this.apply(input);
      await this.settle();
    } finally {
      restore();
    }
    const patches: JsonObject[] = [];
    for (const session of this.sessions.values()) {
      const tree = this.treeOf(session);
      const old = before.get(session.id);
      const ops: JsonObject[] = [];
      let view: Json | undefined;
      if (old === undefined || generations.get(session.id) !== session.generation) {
        ops.push({ op: 'replace', id: ROOT, node: tree.root as JsonObject });
        view = tree.view as Json;
      } else {
        diffNode(old.root as JsonObject, tree.root as JsonObject, ops);
      }
      session.tree = tree;
      if (ops.length > 0) {
        patches.push({
          session: session.id,
          generation: String(session.generation),
          ...(view === undefined ? {} : { view }),
          ops,
        });
      }
    }
    return { patches, effects: this.effects };
  }

  /** The session's current tree (`render-tree.v1`). */
  tree(session: string): JsonObject | undefined {
    return this.sessions.get(session)?.tree;
  }

  private effectId(): string {
    this.nextEffect += 1;
    return `e${this.nextEffect}`;
  }

  // ---- inputs ----

  private apply(input: JsonObject): void {
    switch (input.kind) {
      case 'open':
        this.open(input);
        return;
      case 'answer':
        this.answer(input.id as string, input.result as JsonObject);
        return;
      case 'event':
        this.event(input);
        return;
      case 'realtime':
        this.realtime(input.frame as JsonObject);
        return;
      case 'close': {
        const session = this.sessions.get(input.session as string);
        if (session !== undefined) {
          this.halt(session, true);
          this.sessions.delete(session.id);
        }
        return;
      }
      default:
        throw new Error(`renderCore: input ${String(input.kind)} is the Rust core's`);
    }
  }

  private open(input: JsonObject): void {
    const target = input.target as JsonObject;
    if (typeof target.view !== 'string') {
      throw new Error("renderCore: a route target is the Rust core's");
    }
    this.nextSession += 1;
    const session: Session = {
      id: `s${this.nextSession}`,
      view: target.view,
      params: (target.params ?? {}) as Record<string, string>,
      setup: input.area === 'setup',
      preview: input.preview === true,
      generation: 1,
      phase: 'watching',
      subscriptionId: null,
      acked: false,
      ackTimer: null,
      renderRead: null,
      admitted: null,
      controller: null,
      shown: false,
      holds: new Map(),
      tree: {},
    };
    this.sessions.set(session.id, session);
    this.admit(session);
  }

  /** kn-shell's gate: a fresh watch; an app view reads its render after the ack, a setup one at once. */
  private admit(session: Session): void {
    session.subscriptionId = this.uuid();
    session.acked = false;
    session.phase = 'watching';
    this.effects.push({
      kind: 'realtime.send',
      frame: { type: 'view.subscribe', subscriptionId: session.subscriptionId, view: session.view },
    });
    if (session.setup) {
      this.readRender(session);
      return;
    }
    const generation = session.generation;
    session.ackTimer = this.timer(session.id, ACK_TIMEOUT_MS, () => {
      if (session.generation !== generation) return;
      session.ackTimer = null;
      if (session.phase === 'watching') session.phase = 'error';
    });
  }

  private readRender(session: Session): void {
    session.phase = 'reading';
    const generation = session.generation;
    const client = this.client(session.id, REQUEST_TIMEOUT_MS);
    const current = () => this.sessions.get(session.id) === session && session.generation === generation;
    session.renderRead = 'pending';
    client.get<unknown>(`/api/ui-views/${session.view}/render`).then(
      (response) => {
        if (!current()) return;
        session.renderRead = null;
        const view = admittedView(response.data, session.view);
        if (view === null) {
          this.fail(session, 'error');
          return;
        }
        session.admitted = view;
        session.phase = 'open';
        this.mount(session, view);
      },
      (error: unknown) => {
        if (!current() || isAbort(error)) return;
        session.renderRead = null;
        this.fail(session, error instanceof ApiError && error.status === 404 ? 'not-found' : 'error');
      },
    );
  }

  /** The gate closes on a refused render: its watch ends. */
  private fail(session: Session, phase: 'not-found' | 'error'): void {
    this.endWatch(session);
    session.phase = phase;
  }

  private endWatch(session: Session): void {
    if (session.subscriptionId !== null) {
      this.effects.push({
        kind: 'realtime.send',
        frame: { type: 'view.unsubscribe', subscriptionId: session.subscriptionId },
      });
      session.subscriptionId = null;
    }
  }

  /** Ends the session's generation: its watch, its reads and its tree. */
  private halt(session: Session, unsubscribe: boolean): void {
    if (unsubscribe) this.endWatch(session);
    else session.subscriptionId = null;
    for (const hold of session.holds.values()) hold.release();
    session.holds.clear();
    session.controller?.stop();
    session.controller = null;
    session.admitted = null;
    session.shown = false;
    for (const [id, pending] of [...this.pending]) {
      if (pending.session === session.id && pending.kind !== 'timer') {
        this.cancel(id);
      }
    }
    if (session.ackTimer !== null) session.ackTimer = null;
  }

  private mount(session: Session, view: AdmittedView): void {
    const manifest = this.options.manifest;
    const client = this.client(session.id, view.limits.sourceTimeoutMs);
    const adapterClient = this.client(session.id, REQUEST_TIMEOUT_MS);
    const adapters: ViewAdapters = this.adapters(adapterClient);
    const controller = new ViewController(
      view.definition,
      view.limits,
      { ...session.params },
      {
        client,
        navigate: (route, params) =>
          this.effects.push({ kind: 'navigate', route, params: { ...params }, replace: false }),
        toast: (text, severity) => this.effects.push({ kind: 'toast', severity, text }),
        message: (key, values) => {
          const text = manifest.messages?.[key];
          return text === undefined
            ? undefined
            : text.replace(/\{([A-Za-z0-9_]+)\}/g, (_, name: string) => textOf(values[name]));
        },
        loadFormula: () => Promise.reject(new Error("formula bindings are the Rust core's fixtures")),
        formulaEnvironment: () => ({ now: this.now, tz: viewTimeZone(null, this.options.context.timeZone) }),
        weekStart: this.options.context.weekStart,
        stateInit: (type) => this.registry.entries.get(type)?.stateInit,
        adapters,
        confirm: (prompt) => this.confirm(session.id, prompt),
        reread: () => undefined,
        inert: session.preview
          ? (action) => this.effects.push({ kind: 'inert', session: session.id, action })
          : undefined,
        moduleRoutes: () => (manifest.moduleRoutes ?? []) as never,
      },
    );
    session.controller = controller;
    controller.start();
  }

  private adapters(client: ApiClient): ViewAdapters {
    const table = this.options.manifest.adapters ?? {};
    const rebind =
      (adapter: ViewAdapter): ViewAdapter =>
      (input, context: ViewAdapterContext) =>
        adapter(input, { ...context, client });
    const flow = createFlowAdapter();
    const module = createModuleAdapter();
    return {
      ...(table.module === true
        ? {
            module: (operation: string) => {
              const handler = module(operation);
              return handler === undefined ? undefined : rebind(handler);
            },
          }
        : {}),
      flow: Object.fromEntries(
        (table.flow ?? [])
          .filter((name) => Object.hasOwn(flow, name))
          .map((name) => [name, rebind(flow[name] as ViewAdapter)]),
      ),
    };
  }

  private confirm(session: string, prompt: ViewConfirmPrompt): Promise<boolean> {
    if (this.confirmOpen) {
      return Promise.resolve(false);
    }
    this.confirmOpen = true;
    const id = this.effectId();
    this.effects.push({ kind: 'confirm', id, prompt: { ...(prompt as unknown as JsonObject) } });
    return new Promise<boolean>((resolve) => {
      this.pending.set(id, {
        session,
        kind: 'confirm',
        resolve: (result) => {
          this.confirmOpen = false;
          resolve(result.confirmed === true);
        },
        reject: () => {
          this.confirmOpen = false;
          resolve(false);
        },
      });
    });
  }

  private timer(session: string | null, afterMs: number, fired: () => void): string {
    const id = this.effectId();
    this.effects.push({ kind: 'timer', id, afterMs });
    this.pending.set(id, { session, kind: 'timer', resolve: () => fired(), reject: () => undefined });
    return id;
  }

  private cancel(id: string): void {
    const pending = this.pending.get(id);
    if (pending === undefined) return;
    this.pending.delete(id);
    if (pending.kind === 'timer') return;
    this.effects.push({ kind: 'cancel', id });
    pending.reject(abortError());
  }

  private answer(id: string, result: JsonObject): void {
    const pending = this.pending.get(id);
    if (pending === undefined) {
      // A late answer to a cancelled or unknown id is dropped (R12).
      return;
    }
    this.pending.delete(id);
    if (pending.kind === 'http' && result.status === 401) {
      this.signOut();
      return;
    }
    pending.resolve(result);
  }

  /** R43: an answered `401` ends every session; nothing is retried. */
  private signOut(): void {
    for (const session of [...this.sessions.values()]) {
      this.halt(session, false);
      this.sessions.delete(session.id);
    }
    this.effects.push({ kind: 'signedOut' });
  }

  private realtime(frame: JsonObject): void {
    const host = frame.type === 'disconnected' || frame.type === 'credentialsLost';
    for (const session of [...this.sessions.values()]) {
      if (!host && (session.subscriptionId === null || frame.subscriptionId !== session.subscriptionId)) continue;
      if (frame.type === 'view.subscribed') {
        if (session.acked) continue;
        session.acked = true;
        session.ackTimer = null;
        if (!session.setup && (session.phase === 'watching' || session.phase === 'error')) this.readRender(session);
        continue;
      }
      if (frame.type === 'view.denied') {
        this.halt(session, !host);
        session.generation += 1;
        session.phase = 'not-found';
        continue;
      }
      if (host || frame.type === 'view.invalidated' || frame.type === 'view.unavailable' || frame.type === 'resync') {
        // The gate closes: retire the watch, abort the reads, clear the tree, then a fresh watch.
        this.halt(session, !host);
        session.generation += 1;
        this.admit(session);
      }
    }
  }

  private event(input: JsonObject): void {
    const session = this.sessions.get(input.session as string);
    const controller = session?.controller;
    if (session === undefined || controller === null || controller === undefined) return;
    if (String(session.generation) !== input.generation) return;
    const id = input.node as string;
    const name = input.name as string;
    const payload = (input.payload ?? {}) as JsonObject;
    if (id === ROOT) {
      if (name === '$retry' && typeof payload.source === 'string') controller.retrySource(payload.source);
      return;
    }
    const shaped = findNode(session.tree.root as JsonObject, id);
    const definition = findDefinition(controller.definition.nodes, id);
    if (shaped === null || definition === null) return;
    if (name === '$retry') {
      if (shaped.status === 'error') {
        for (const source of controller.sourcesOf(definition)) controller.retrySource(source);
      } else if (shaped.failure !== undefined) {
        void controller.retryAction(id);
      }
      return;
    }
    if (name === '$dismiss') {
      controller.dismissFailure(id);
      return;
    }
    if (name === '$close') {
      controller.closeDialog(id);
      return;
    }
    if (shaped.status !== 'ready' || definition.kind !== 'component') return;
    if (name === 'change' && STATE_INPUTS.has(definition.type)) {
      const props = shaped.props as JsonObject;
      if (typeof props.state === 'string' && 'value' in payload) controller.writeState(props.state, payload.value);
      return;
    }
    if (name === 'loadMore') {
      const entry = this.registry.entries.get(definition.type);
      const names =
        entry === undefined
          ? []
          : sourceRefs(definition as unknown as Record<string, unknown>, entry, controller.definition.sources);
      for (const source of names) controller.loadMore(source);
      return;
    }
    if (Object.hasOwn(definition.events, name)) {
      void controller.dispatch(id, name);
    }
  }

  // ---- the tree ----

  private treeOf(session: Session): JsonObject {
    const view =
      session.admitted === null || !session.shown
        ? { name: null, contentHash: null }
        : { name: session.admitted.name, contentHash: session.admitted.contentHash };
    let root: JsonObject;
    if (session.phase === 'not-found' || session.phase === 'error') {
      root = {
        id: ROOT,
        kind: 'root',
        status: 'error',
        error: { code: session.phase === 'not-found' ? 'VIEW_NOT_FOUND' : 'VIEW_UNAVAILABLE', retryable: false },
        slots: { children: [] },
        model: { controlErrors: [] },
        testId: 'view-runtime',
      };
    } else if (session.controller === null || !session.shown) {
      root = {
        id: ROOT,
        kind: 'root',
        status: 'pending',
        slots: { children: [] },
        model: { controlErrors: [] },
        testId: 'view-runtime',
      };
    } else {
      const projection = toRenderTree(session.controller, this.registry, session.setup);
      root = {
        id: ROOT,
        kind: 'root',
        status: 'ready',
        slots: { children: projection.children },
        model: { controlErrors: [...session.controller.failedControls()] },
        testId: 'view-runtime',
      };
    }
    return { contractVersion: 1, session: session.id, generation: String(session.generation), view, root };
  }

  /**
   * Settles the controller: mounted nodes take their holds (React's layout effects), the
   * controller reconciles, reads start, until nothing moves. The first tree shows once every
   * control source has answered or failed (R37); its generation starts then.
   */
  private async settle(): Promise<void> {
    let quiet = 0;
    let last = '';
    for (let round = 0; round < 200 && quiet < 3; round += 1) {
      await new Promise<void>((resolve) => setImmediate(resolve));
      for (const session of this.sessions.values()) {
        const controller = session.controller;
        if (controller === null) continue;
        const projection = toRenderTree(controller, this.registry, session.setup);
        this.syncHolds(session, controller, projection.holds);
        if (!session.shown && controlsSettled(controller)) {
          session.shown = true;
          session.generation += 1;
        }
      }
      const signature = JSON.stringify([
        this.effects.length,
        [...this.sessions.values()].map((s) => [
          s.phase,
          s.generation,
          s.shown,
          s.controller?.version(),
          [...s.holds.keys()],
        ]),
      ]);
      quiet = signature === last ? quiet + 1 : 0;
      last = signature;
    }
  }

  private syncHolds(
    session: Session,
    controller: ViewController,
    wanted: ReadonlyMap<string, readonly string[]>,
  ): void {
    for (const [id, hold] of [...session.holds]) {
      if (wanted.get(id)?.join('\u0000') !== hold.names) {
        hold.release();
        session.holds.delete(id);
      }
    }
    for (const [id, names] of wanted) {
      if (!session.holds.has(id)) {
        session.holds.set(id, { names: names.join('\u0000'), release: controller.hold(names) });
      }
    }
  }

  // ---- the client: each call is one http effect ----

  private client(session: string, timeoutMs: number): ApiClient {
    const slug = this.options.context.slug ?? 'acme';
    const call = <T>(
      method: string,
      path: string,
      query: ReadonlyArray<readonly [string, string]>,
      headers: JsonObject,
      body: Json | undefined,
      signal: AbortSignal | undefined,
    ): Promise<JsonObject> => {
      const id = this.effectId();
      this.effects.push({
        kind: 'http',
        id,
        method,
        path,
        query: query.map(([name, value]) => [name, value]),
        headers,
        ...(body === undefined ? {} : { body }),
        timeoutMs,
      });
      const timer = this.timer(session, timeoutMs, () => {
        const pending = this.pending.get(id);
        if (pending !== undefined) {
          this.pending.delete(id);
          this.effects.push({ kind: 'cancel', id });
          pending.reject(new ApiError({ kind: 'timeout' }));
        }
      });
      return new Promise<JsonObject>((resolve, reject) => {
        this.pending.set(id, {
          session,
          kind: 'http',
          timer,
          resolve: (result) => {
            if (typeof result.failure === 'string') {
              reject(
                result.failure === 'cancelled'
                  ? abortError()
                  : new ApiError({ kind: result.failure as 'network' | 'timeout' }),
              );
              return;
            }
            resolve(result);
          },
          reject,
        });
        signal?.addEventListener('abort', () => this.cancel(id), { once: true });
      }) as Promise<T & JsonObject>;
    };
    const unslug = (path: string): string => (path.startsWith(`/${slug}/`) ? path.slice(slug.length + 1) : path);
    const pairs = (query: unknown): (readonly [string, string])[] =>
      query === undefined
        ? []
        : Array.isArray(query)
          ? (query as (readonly [string, string])[])
          : Object.entries(query as Record<string, unknown>).map(([name, value]) => [name, String(value)] as const);
    const response = <T>(result: JsonObject): ApiResponse<T> => {
      const status = result.status as number;
      if (status < 200 || status > 299) {
        const body = result.body as JsonObject | undefined;
        throw new ApiError({ kind: 'http', status, errors: (Array.isArray(body?.errors) ? body.errors : []) as never });
      }
      const headers = (result.headers ?? {}) as Record<string, string>;
      return {
        status,
        data: result.body as T,
        etag: headers.ETag ?? null,
        location: headers.Location ?? null,
        requestId: null,
      };
    };
    const linkParts = (link: string): { path: string; query: (readonly [string, string])[] } => {
      const url = new URL(link, 'https://link.invalid');
      return { path: unslug(url.pathname), query: [...url.searchParams.entries()] };
    };
    return {
      slug,
      get: (path, options = {}) =>
        call('GET', path, pairs(options.query), {}, undefined, options.signal).then(response),
      getLink: (link, options = {}) => {
        const { path, query } = linkParts(link);
        return call('GET', path, query, {}, undefined, options.signal).then(response);
      },
      post: (path, body, options = {}) =>
        call('POST', path, pairs(options.query), ifMatch(options.ifMatch), body as Json, options.signal).then(response),
      patch: (path, body, options = {}) =>
        call('PATCH', path, pairs(options.query), ifMatch(options.ifMatch), body as Json, options.signal).then(
          response,
        ),
      delete: (path, options = {}) =>
        call('DELETE', path, pairs(options.query), ifMatch(options.ifMatch), undefined, options.signal).then(response),
      moduleRoute: (request) => {
        const accept = Object.entries(request.headers ?? {}).find(([name]) => name.toLowerCase() === 'accept')?.[1];
        return call(
          request.method,
          unslug(request.path),
          request.query ?? [],
          accept === undefined ? {} : { Accept: accept },
          undefined,
          request.signal,
        ).then((result) => {
          const headers = new Headers();
          for (const [name, value] of Object.entries((result.headers ?? {}) as Record<string, string>))
            headers.set(name, value);
          const text = result.body === undefined ? '' : JSON.stringify(result.body);
          return {
            status: result.status as number,
            headers,
            body: new TextEncoder().encode(text).buffer as ArrayBuffer,
            requestId: null,
          };
        });
      },
      download: () => Promise.reject(new Error("downloads are the Rust core's fixtures")),
    } as ApiClient;
  }
}

function ifMatch(value: string | undefined): JsonObject {
  return value === undefined ? {} : { 'If-Match': value };
}

function isAbort(error: unknown): boolean {
  return error instanceof Error && error.name === 'AbortError';
}

function controlsSettled(controller: ViewController): boolean {
  return Object.entries(controller.definition.sources).every(
    ([name, source]) => !isControl(source) || controller.sourceStatus(name).kind !== 'pending',
  );
}

function findNode(node: JsonObject, id: string): JsonObject | null {
  if (node.id === id) return node;
  for (const children of Object.values((node.slots ?? {}) as Record<string, JsonObject[]>)) {
    for (const child of children) {
      const found = findNode(child, id);
      if (found !== null) return found;
    }
  }
  return null;
}

function findDefinition(nodes: readonly ViewDefinitionNode[], id: string): ViewDefinitionNode | null {
  for (const node of nodes) {
    if (node.id === id) return node;
    if (node.kind === 'component') {
      for (const children of Object.values(node.slots)) {
        const found = findDefinition(children, id);
        if (found !== null) return found;
      }
    }
  }
  return null;
}

/**
 * The controller's own source timeouts never fire here (the core's `timer` effect is the
 * guarantee, R13), and `crypto.randomUUID` is the core's counter (R19).
 */
function stubGlobals(uuid: () => string): () => void {
  const setTimer = globalThis.setTimeout;
  const clearTimer = globalThis.clearTimeout;
  const randomUUID = globalThis.crypto.randomUUID;
  globalThis.setTimeout = (() => 0) as unknown as typeof setTimeout;
  globalThis.clearTimeout = (() => undefined) as typeof clearTimeout;
  Object.defineProperty(globalThis.crypto, 'randomUUID', { value: uuid, configurable: true, writable: true });
  return () => {
    globalThis.setTimeout = setTimer;
    globalThis.clearTimeout = clearTimer;
    Object.defineProperty(globalThis.crypto, 'randomUUID', { value: randomUUID, configurable: true, writable: true });
  };
}

export type { ViewDefinition };
