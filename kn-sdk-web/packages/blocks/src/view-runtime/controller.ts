/**
 * The headless core of one mounted view (spec p2/29): its typed state, the sources, the action
 * runner and the binding resolver, with no React. One controller lives for one mounted view
 * version under one principal: a new principal, tenant or definition is a new controller, and
 * `stop` makes every late completion of the old one a no-op.
 *
 * Reads go through the ordinary record API as the signed-in caller. A generation captured before
 * a read or an action must still match before its result touches anything.
 */
import type { FormulaEnvironment, FormulaFieldSchema, FormulaValue, FormulaValues } from '@kn/formula';
import {
  type ApiClient,
  classifyError,
  recordPath,
  records,
  type ViewDefinition,
  type ViewDefinitionAction,
  type ViewDefinitionComponentNode,
  type ViewDefinitionNode,
  type ViewDefinitionQuerySource,
  type ViewDefinitionSource,
  type ViewRenderDocumentEffectiveLimits,
} from '@kn/sdk';
import { initDateRange, type ViewClock } from '../date-range/init.ts';
import type { ModuleRouteRef } from '../module-route-button/redirect.ts';
import {
  AGGREGATE_MEASURES,
  type AggregateMeasure,
  type AggregateSpec,
  aggregatePairs,
  labelGroups,
} from './aggregate.ts';
import {
  bindingRefs,
  isBinding,
  isControl,
  sourceDependencies,
  sourceInputs,
  sourceOrder,
  walkNodes,
} from './check.ts';
import { weekStartOf } from './clock.ts';
import { FormulaHost, type FormulaLoader, fieldTypeOf } from './formula.ts';
import { createViewState, type ViewState } from './state.ts';
import { canonical, deepFreeze, isRecord, ownValue, type ValueSchema, valueProblem } from './values.ts';

/** What a binding resolved to. Missing or denied data stays missing; nothing coerces it. */
export type Resolved =
  | { readonly kind: 'value'; readonly value: unknown }
  | { readonly kind: 'missing' }
  | { readonly kind: 'pending' }
  | { readonly kind: 'error' };

const MISSING: Resolved = { kind: 'missing' };
const PENDING: Resolved = { kind: 'pending' };
const FAILED: Resolved = { kind: 'error' };

/**
 * A question an adapter puts to the user before it acts (spec p2/41 R19), rendered by the
 * runtime. `title`, `confirm` and `cancel` are message keys; `name` is data from the server, shown
 * as text in its own element, outside any message. Test ids: `<testId>-dialog`, `<testId>-name`,
 * `<testId>-confirm`, `<testId>-cancel`.
 */
export interface ViewConfirmPrompt {
  readonly testId: string;
  readonly title: string;
  readonly name: string;
  readonly confirm: string;
  readonly cancel: string;
}

/** What the runtime gives an adapter for one run. */
export interface ViewAdapterContext {
  /** The view's client: the signed-in caller's (a preview's refuses writes). */
  readonly client: ApiClient;
  /** Asks the user; true to go on. False when they cancel or the view goes away. */
  confirm(prompt: ViewConfirmPrompt): Promise<boolean>;
  /**
   * The page's sources and lists read again (kn-dev spec p6/06 C15): an adapter whose call changed
   * records calls it, so the change shows without a reload.
   */
  reread(): void;
}

/** An adapter's run that the user stopped: the event's action list ends there, with no error. */
export const ADAPTER_CANCELLED = 'cancelled';

/**
 * A registered extension action (spec p2/29 Q2). No adapter means the capability is not installed.
 * A rejection is the action's failure; resolving with `ADAPTER_CANCELLED` ends the action list
 * quietly; any other value is success.
 */
export type ViewAdapter = (input: Readonly<Record<string, unknown>>, context: ViewAdapterContext) => Promise<unknown>;
/** A fixed table of operations, by operation key. */
export type ViewAdapterTable = Readonly<Record<string, ViewAdapter>>;
/**
 * The `module` adapter (kn-dev spec p6/06 C15): asked for any operation of the key grammar whose
 * first segment is not first-party, since every installed module brings its own operations.
 * `undefined` is an operation it does not run.
 */
export type ViewModuleAdapter = (operation: string) => ViewAdapter | undefined;
export interface ViewAdapters {
  readonly module?: ViewModuleAdapter | undefined;
  readonly service?: ViewAdapterTable | undefined;
  readonly flow?: ViewAdapterTable | undefined;
}

/** The first segments of first-party keys: never a module's operation. */
const FIRST_PARTY = new Set(['kn', 'shell', 'core']);

/**
 * An adapter's failure with its own code and copy (kn-dev spec p6/06 C15). Any other rejection is
 * `VIEW_ACTION_FAILED`, which the user may retry.
 */
export class ViewActionRefusal extends Error {
  override readonly name = 'ViewActionRefusal';
  constructor(readonly failure: ActionFailure) {
    super(failure.code);
  }
}

export type ToastSeverity = 'info' | 'success' | 'warning' | 'error';

export interface ViewPorts {
  readonly client: ApiClient;
  navigate(route: string, params: Readonly<Record<string, string>>): void;
  toast(message: string, severity: ToastSeverity): void;
  /** The text of a `$message` key; undefined renders the key, visibly (spec p2/41 → Copy). */
  message(key: string, values: Readonly<Record<string, unknown>>): string | undefined;
  readonly loadFormula: FormulaLoader;
  formulaEnvironment(): FormulaEnvironment;
  /** `calendar.week-start` (kn-dev spec p2/43 R8): an ISO weekday 1–7; absent is Monday. */
  readonly weekStart?: number | undefined;
  /** A component's state initializer (kn-dev spec p2/43 R31), from the compiled table. */
  readonly stateInit?: ((type: string) => string | null | undefined) | undefined;
  readonly adapters?: ViewAdapters | undefined;
  /** Asks the user for an adapter; without it an adapter that asks gets false. */
  readonly confirm?: ((prompt: ViewConfirmPrompt) => Promise<boolean>) | undefined;
  /** The host's lists read again: called with the view's own `reread` (kn-dev spec p6/06 C15). */
  readonly reread?: (() => void) | undefined;
  /** Preview (spec p2/35 R15): a navigation, submit or invoke does not run, and this is told instead. */
  readonly inert?: ((action: InertAction) => void) | undefined;
  /**
   * The UI manifest's `moduleRoutes` (kn-dev spec p4/12 C34): where a `module-route` source finds
   * its route (kn-dev spec p4/16 G1). Absent: no module route is callable.
   */
  readonly moduleRoutes?: (() => readonly ModuleRouteRef[]) | undefined;
}

/** The actions a preview does not run. */
export type InertAction = 'navigate' | 'submitForm' | 'invoke';

export type ActionFailureCode =
  | 'VIEW_STATE_INVALID'
  | 'VIEW_ACTION_FAILED'
  | 'VIEW_ACTION_UNRESOLVED'
  | 'VIEW_ADAPTER_UNAVAILABLE';

export interface ActionFailure {
  readonly code: ActionFailureCode;
  /** A remote action may be tried again, by the user only. */
  readonly retryable: boolean;
  /** The copy shown instead of the code's own; absent shows the code's. */
  readonly message?: ActionFailureMessage | undefined;
}

/**
 * A failure's own copy: `key` is a `ui-messages` key read like a `$message`; with no text for it,
 * the `@kn/blocks` message `fallback` filled with `values` (data shown as text).
 */
export interface ActionFailureMessage {
  readonly key: string;
  readonly fallback: string;
  readonly values: Readonly<Record<string, string>>;
}

type ReadSpec =
  | {
      readonly kind: 'query';
      readonly collection: string;
      readonly select: readonly string[];
      readonly filter: Readonly<Record<string, Readonly<Record<string, unknown>>>>;
      readonly sort: readonly string[] | undefined;
      readonly pageSize: number;
    }
  | { readonly kind: 'record'; readonly collection: string; readonly select: readonly string[]; readonly id: string }
  | {
      readonly kind: 'module-route';
      readonly module: string;
      readonly route: string;
      readonly params: readonly string[];
      readonly query: ReadonlyArray<readonly [string, string]>;
      readonly pageSize: number | undefined;
    }
  | AggregateSpec;

/** A `module-route` read's answer that was not a `2xx` (kn-dev spec p4/16 G1). */
export interface ModuleRouteError {
  /** The answer's status; null when no request was made. */
  readonly status: number | null;
  /** The first error object's `code`. */
  readonly code: string | null;
}

/** Thrown by a `module-route` read that got no usable `2xx`: the read fails, `error` stays readable. */
class ModuleRouteFailure extends Error {
  constructor(readonly error: ModuleRouteError) {
    super('module route read failed');
  }
}

const JSON_API = 'application/vnd.api+json';
/** A `module-route` answer is a page of rows: the client's cap on one answer. */
const MAX_MODULE_ANSWER_BYTES = 4 * 1024 * 1024;

/** A source's paging, for a block that reads it whole (kn-dev spec p4/16 G2). */
export interface SourcePaging {
  /** A next page exists. */
  readonly more: boolean;
  /** A next page is being read. */
  readonly loading: boolean;
  /** The last next page failed; `loadMore` tries again. */
  readonly failed: boolean;
}

interface Read {
  readonly key: string;
  readonly spec: ReadSpec;
  status: 'queued' | 'running' | 'ready' | 'error';
  value: unknown;
  /** The next page's link (`links.next`), when the answer had one. */
  next: string | null;
  /** A next page in flight, or the last one failed. */
  paging: 'idle' | 'loading' | 'failed';
  denied: boolean;
  users: number;
  readonly abort: AbortController;
  timer: ReturnType<typeof setTimeout> | null;
  /** Holds a concurrency slot until settled or abandoned. */
  slot: boolean;
}

interface SourceEntry {
  /** The canonical input of the current read, or null when none is wanted. */
  key: string | null;
  /** Why there is no read: nobody holds it, or its input is not available. */
  blocked: 'idle' | 'pending' | 'missing' | 'error';
}

/** Completed reads kept for this mounted view: one read per canonical input. */
const MAX_KEPT_READS = 64;

type Input =
  | { readonly kind: 'ready'; readonly key: string; readonly spec: ReadSpec }
  | { readonly kind: 'pending' | 'missing' | 'error' | 'idle' };

export class ViewController {
  readonly definition: ViewDefinition;
  readonly limits: ViewRenderDocumentEffectiveLimits;
  private readonly state: ViewState;
  private readonly formula: FormulaHost;
  private readonly entries = new Map<string, SourceEntry>();
  private readonly order: readonly string[];
  private readonly reads = new Map<string, Read>();
  private readonly queue: Read[] = [];
  private readonly holds = new Map<string, number>();
  private readonly listeners = new Set<() => void>();
  private readonly nodes = new Map<string, ViewDefinitionNode>();
  private readonly dialogs = new Set<string>();
  private readonly dialogTargets = new Set<string>();
  private readonly forms = new Map<string, () => Promise<boolean>>();
  private readonly running = new Set<string>();
  private readonly failures = new Map<
    string,
    { readonly failure: ActionFailure; readonly event: string; readonly index: number }
  >();
  private route: Readonly<Record<string, string>>;
  private active = 0;
  private generation = 0;
  private live = false;
  private scheduled = false;
  private revision = 0;

  constructor(
    definition: ViewDefinition,
    limits: ViewRenderDocumentEffectiveLimits,
    route: Readonly<Record<string, string>>,
    private readonly ports: ViewPorts,
  ) {
    this.definition = deepFreeze(definition);
    this.limits = limits;
    this.route = route;
    this.state = createViewState(definition.state);
    this.initialize();
    this.order = sourceOrder(definition.sources) ?? [];
    this.formula = new FormulaHost(ports.loadFormula, ports.formulaEnvironment(), () => this.changed());
    for (const name of this.order) {
      this.entries.set(name, { key: null, blocked: 'idle' });
    }
    for (const { node } of walkNodes(definition.nodes)) {
      this.nodes.set((node as ViewDefinitionNode).id, node as ViewDefinitionNode);
    }
    for (const action of Object.values(definition.actions)) {
      if (action.kind === 'openDialog' || action.kind === 'closeDialog') {
        this.dialogTargets.add(action.nodeId);
      }
    }
  }

  // ---- lifecycle --------------------------------------------------------------------------

  /** Admitted and mounted: control reads start now. */
  /** The clock every initializer, bucket and range reads (kn-dev spec p2/43 R10, R30). */
  clock(): ViewClock {
    const environment = this.ports.formulaEnvironment();
    return { now: environment.now, timeZone: environment.tz, weekStart: weekStartOf(this.ports.weekStart) };
  }

  /**
   * Each node's state initializer (kn-dev spec p2/43 R31), before any source starts: its entries
   * are validated against their schemas and written in one commit; an entry that does not fit is
   * left at its default.
   */
  private initialize(): void {
    const init = this.ports.stateInit;
    if (init === undefined) {
      return;
    }
    for (const { node } of walkNodes(this.definition.nodes)) {
      const component = node as ViewDefinitionNode;
      if (component.kind !== 'component' || init(component.type) !== 'date-range') {
        continue;
      }
      const entries = initDateRange(component.props, this.clock());
      for (const [name, value] of Object.entries(entries ?? {})) {
        this.state.replace(name, value);
      }
    }
  }

  start(): void {
    if (this.live) {
      return;
    }
    this.live = true;
    this.schedule();
  }

  /** Aborts every read and retires the generation. Safe to `start` again (React's strict effects). */
  stop(): void {
    this.live = false;
    this.generation += 1;
    for (const read of this.reads.values()) {
      this.abandon(read);
    }
    this.reads.clear();
    this.queue.length = 0;
    this.active = 0;
    for (const entry of this.entries.values()) {
      entry.key = null;
      entry.blocked = 'idle';
    }
    this.running.clear();
    this.formula.release();
  }

  subscribe = (listener: () => void): (() => void) => {
    this.listeners.add(listener);
    return () => {
      this.listeners.delete(listener);
    };
  };

  version = (): number => this.revision;

  private changed(): void {
    this.revision += 1;
    for (const listener of [...this.listeners]) {
      listener();
    }
    this.schedule();
  }

  /** Coalesces a burst of mounts, holds and completions into one reconcile. */
  private schedule(): void {
    if (this.scheduled) {
      return;
    }
    this.scheduled = true;
    queueMicrotask(() => {
      this.scheduled = false;
      this.reconcile();
    });
  }

  setRoute(route: Readonly<Record<string, string>>): void {
    if (canonical(route) !== canonical(this.route)) {
      this.route = route;
      this.changed();
    }
  }

  // ---- bindings ---------------------------------------------------------------------------

  /** A literal stays itself; a binding resolves against the current route, state and sources. */
  resolve(value: unknown): Resolved {
    if (!isBinding(value)) {
      return { kind: 'value', value };
    }
    if (typeof value.$route === 'string') {
      const param = ownValue(this.route, value.$route);
      return typeof param === 'string' ? { kind: 'value', value: param } : MISSING;
    }
    if (typeof value.$state === 'string') {
      return this.state.declared(value.$state) ? { kind: 'value', value: this.state.values()[value.$state] } : MISSING;
    }
    if (typeof value.$source === 'string') {
      return this.resolveSource(value.$source, value.path);
    }
    if (typeof value.$message === 'string') {
      return this.resolveMessage(value.$message, value.values);
    }
    if (typeof value.$formula === 'string') {
      return this.resolveFormula(value.$formula, value.inputs);
    }
    return FAILED;
  }

  private resolveSource(name: string, path: unknown): Resolved {
    const segments = Array.isArray(path) ? path : [];
    const status = this.sourceStatus(name);
    if (status.kind === 'error' && segments[0] === 'error') {
      // A failed module-route read keeps its `error` readable (kn-dev spec p4/16 G1).
      const failed = this.readOf(name);
      if (failed !== undefined && isRecord(failed.value)) {
        return this.walk(failed.value, segments);
      }
    }
    if (status.kind !== 'value') {
      return status;
    }
    return this.walk(status.value, segments);
  }

  private walk(start: unknown, segments: readonly unknown[]): Resolved {
    let current = start;
    for (const segment of segments) {
      current = ownValue(current, segment as string | number);
      if (current === undefined) {
        return MISSING;
      }
    }
    return { kind: 'value', value: current };
  }

  private resolveMessage(key: string, values: unknown): Resolved {
    const resolved: Record<string, unknown> = {};
    for (const [name, binding] of Object.entries(isRecord(values) ? values : {})) {
      const value = this.resolve(binding);
      if (value.kind === 'pending' || value.kind === 'error') {
        return value;
      }
      if (value.kind === 'value') {
        resolved[name] = value.value;
      }
    }
    return { kind: 'value', value: this.ports.message(key, resolved) ?? key };
  }

  private resolveFormula(expression: string, inputs: unknown): Resolved {
    const schema: Record<string, { readonly type: FormulaFieldSchema[string]['type']; readonly nullable: true }> = {};
    const values: Record<string, FormulaValue | undefined> = {};
    for (const [name, binding] of Object.entries(isRecord(inputs) ? inputs : {})) {
      const value = this.resolve(binding);
      if (value.kind !== 'value') {
        // A missing or denied input cannot become present through a formula.
        return value;
      }
      const stateName = isRecord(binding) && typeof binding.$state === 'string' ? binding.$state : null;
      const type = fieldTypeOf(stateName === null ? undefined : this.state.schemaOf(stateName), value.value);
      if (type === null) {
        return MISSING;
      }
      schema[name] = { type, nullable: true };
      values[name] = value.value as FormulaValue;
    }
    return this.formula.evaluate(expression, schema, values as FormulaValues);
  }

  // ---- sources ----------------------------------------------------------------------------

  /** The whole normalized result of a source, or why there is none. */
  sourceStatus(name: string): Resolved {
    const entry = this.entries.get(name);
    if (entry === undefined) {
      return MISSING;
    }
    if (entry.key === null) {
      return entry.blocked === 'missing' ? MISSING : entry.blocked === 'error' ? FAILED : PENDING;
    }
    const read = this.reads.get(entry.key);
    if (read === undefined || read.status === 'queued' || read.status === 'running') {
      return PENDING;
    }
    return read.status === 'ready' ? { kind: 'value', value: read.value } : FAILED;
  }

  /** Control sources that failed, for the view-level diagnostics. */
  failedControls(): readonly string[] {
    return this.order.filter(
      (name) => isControl(this.definition.sources[name]) && this.sourceStatus(name).kind === 'error',
    );
  }

  /**
   * An enabled mounted consumer's hold on its sources. Releasing the last hold aborts a pending
   * read; control sources need no hold.
   */
  hold(names: readonly string[]): () => void {
    for (const name of names) {
      this.holds.set(name, (this.holds.get(name) ?? 0) + 1);
    }
    this.schedule();
    return () => {
      for (const name of names) {
        const count = (this.holds.get(name) ?? 1) - 1;
        if (count <= 0) {
          this.holds.delete(name);
        } else {
          this.holds.set(name, count);
        }
      }
      this.schedule();
    };
  }

  /** Repeats a failed read, and nothing else (spec p2/29 R8). */
  retrySource(name: string): void {
    const entry = this.entries.get(name);
    if (entry?.key === null || entry === undefined) {
      return;
    }
    const read = this.reads.get(entry.key);
    if (read?.status === 'error') {
      this.reads.delete(read.key);
      entry.key = null;
      entry.blocked = 'pending';
      this.changed();
    }
  }

  /**
   * Every source reads again, and the host's lists too (kn-dev spec p6/06 C15): an adapter's call
   * changed records. A read in flight is abandoned, since it may have started before the change.
   */
  reread(): void {
    if (!this.live) {
      return;
    }
    for (const read of this.reads.values()) {
      this.abandon(read);
    }
    this.reads.clear();
    for (const entry of this.entries.values()) {
      if (entry.key !== null) {
        entry.key = null;
        entry.blocked = 'pending';
      }
    }
    this.ports.reread?.();
    this.changed();
  }

  /** The text of a `ui-messages` key, as a `$message` reads it; undefined when there is none. */
  message(key: string, values: Readonly<Record<string, unknown>> = {}): string | undefined {
    return this.ports.message(key, values);
  }

  /** Control sources plus every held source and its dependency closure. */
  private needed(): Set<string> {
    const needed = new Set<string>();
    const visit = (name: string): void => {
      if (needed.has(name) || !Object.hasOwn(this.definition.sources, name)) {
        return;
      }
      needed.add(name);
      for (const dependency of sourceDependencies(this.definition.sources[name])) {
        visit(dependency);
      }
    };
    for (const name of this.order) {
      if (isControl(this.definition.sources[name]) || this.holds.has(name)) {
        visit(name);
      }
    }
    return needed;
  }

  private inputOf(source: ViewDefinitionSource): Input {
    const resolved = new Map<string, unknown>();
    for (const { value, pointer } of sourceInputs(source)) {
      const result = this.resolve(value);
      if (result.kind !== 'value') {
        // An unavailable prerequisite never widens the query.
        return { kind: result.kind };
      }
      if (
        source.kind === 'module-route' &&
        pointer.startsWith('/query/') &&
        (result.value === null || result.value === '')
      ) {
        // An empty filter is no filter: the parameter is left out and the read still goes.
        continue;
      }
      const usable =
        source.kind === 'module-route'
          ? routeValue(pointer, result.value) !== null
          : typeof result.value === 'string' ||
            ((source.kind === 'query' || (source.kind === 'aggregate' && pointer !== '/timeBucket')) &&
              (typeof result.value === 'number' || typeof result.value === 'boolean' || Array.isArray(result.value)));
      if (!usable) {
        return { kind: 'missing' };
      }
      resolved.set(pointer, source.kind === 'module-route' ? routeValue(pointer, result.value) : result.value);
    }
    const spec =
      source.kind === 'record'
        ? recordSpec(source, resolved)
        : source.kind === 'module-route'
          ? moduleRouteSpec(source, resolved)
          : source.kind === 'aggregate'
            ? aggregateSpec(source, resolved, this.ports.formulaEnvironment().tz)
            : querySpec(source, resolved);
    return { kind: 'ready', key: canonical(spec), spec };
  }

  private reconcile(): void {
    if (!this.live) {
      return;
    }
    const needed = this.needed();
    let moved = false;
    for (const name of this.order) {
      const entry = this.entries.get(name) as SourceEntry;
      const source = this.definition.sources[name] as ViewDefinitionSource;
      const input: Input = needed.has(name) ? this.inputOf(source) : { kind: 'idle' };
      const key = input.kind === 'ready' ? input.key : null;
      if (entry.key !== key) {
        moved = true;
        if (entry.key !== null) {
          this.releaseRead(entry.key);
        }
        entry.key = key;
        if (input.kind === 'ready') {
          this.acquireRead(input.key, input.spec);
        }
      }
      if (input.kind !== 'ready' && entry.blocked !== input.kind) {
        moved = true;
        entry.blocked = input.kind;
      }
    }
    this.pump();
    if (moved) {
      this.revision += 1;
      for (const listener of [...this.listeners]) {
        listener();
      }
    }
  }

  private acquireRead(key: string, spec: ReadSpec): void {
    const known = this.reads.get(key);
    if (known !== undefined) {
      known.users += 1;
      return;
    }
    const read: Read = {
      key,
      spec,
      status: 'queued',
      value: undefined,
      next: null,
      paging: 'idle',
      denied: false,
      users: 1,
      abort: new AbortController(),
      timer: null,
      slot: false,
    };
    this.reads.set(key, read);
    this.queue.push(read);
  }

  private releaseRead(key: string): void {
    const read = this.reads.get(key);
    if (read === undefined) {
      return;
    }
    read.users -= 1;
    if (read.users > 0) {
      return;
    }
    if (read.status === 'ready') {
      this.trimReads();
      return;
    }
    this.abandon(read);
    this.reads.delete(key);
  }

  /** Oldest unused results go first; a read still in use is never dropped. */
  private trimReads(): void {
    for (const read of this.reads.values()) {
      if (this.reads.size <= MAX_KEPT_READS) {
        return;
      }
      if (read.users === 0 && read.status === 'ready') {
        this.reads.delete(read.key);
      }
    }
  }

  /** Aborts a read and gives its slot back at once: a late completion finds nothing to do. */
  private abandon(read: Read): void {
    if (read.status === 'queued' || read.status === 'running') {
      read.abort.abort();
    }
    if (read.timer !== null) {
      clearTimeout(read.timer);
      read.timer = null;
    }
    if (read.slot) {
      read.slot = false;
      this.active -= 1;
    }
    const queued = this.queue.indexOf(read);
    if (queued !== -1) {
      this.queue.splice(queued, 1);
    }
  }

  private pump(): void {
    while (this.active < this.limits.maxSourceConcurrency) {
      const read = this.queue.shift();
      if (read === undefined) {
        return;
      }
      this.launch(read);
    }
  }

  private launch(read: Read): void {
    const generation = this.generation;
    read.status = 'running';
    read.slot = true;
    this.active += 1;
    read.timer = setTimeout(() => read.abort.abort(), this.limits.sourceTimeoutMs);
    const settle = (apply: () => void): void => {
      // A late completion of an abandoned read or a retired generation changes nothing.
      if (generation !== this.generation || this.reads.get(read.key) !== read || !read.slot) {
        return;
      }
      if (read.timer !== null) {
        clearTimeout(read.timer);
        read.timer = null;
      }
      read.slot = false;
      this.active -= 1;
      apply();
      this.changed();
    };
    this.fetch(read.spec, read.abort.signal).then(
      ({ value, next }) =>
        settle(() => {
          read.status = 'ready';
          read.value = value;
          read.next = next;
        }),
      (error: unknown) =>
        settle(() => {
          read.status = 'error';
          if (error instanceof ModuleRouteFailure) {
            read.value = deepFreeze({ data: null, meta: null, error: error.error });
            read.denied = error.error.status === 403;
          } else {
            read.denied = classifyError(error) === 'forbidden';
          }
        }),
    );
  }

  /**
   * One page, through the ordinary record API or a module's own route; the result is frozen and
   * holds only `data`, `meta` and, for a module route, `error`. `next` is the page's `links.next`.
   */
  private async fetch(spec: ReadSpec, signal: AbortSignal): Promise<{ value: unknown; next: string | null }> {
    if (spec.kind === 'module-route') {
      const route = this.findRoute(spec.module, spec.route);
      if (route === null) {
        throw new ModuleRouteFailure({ status: null, code: null });
      }
      const page = await this.moduleRead(routePath(this.ports.client.slug, route, spec.params), spec.query, signal);
      return { value: deepFreeze({ data: page.data, meta: page.meta, error: null }), next: page.next };
    }
    if (spec.kind === 'aggregate') {
      const answer = await this.ports.client.get<unknown>(`${recordPath(spec.collection)}/_aggregate`, {
        query: aggregatePairs(spec),
        signal,
      });
      const labelled = await labelGroups(spec, answer.data, {
        client: this.ports.client,
        message: (key) => this.ports.message(key, {}),
        timeZone: spec.timeZone,
        signal,
      });
      const document = labelled as { data?: unknown; meta?: unknown };
      return { value: deepFreeze({ data: document.data, meta: document.meta ?? null }), next: null };
    }
    const fields = spec.select.length > 0 ? { [spec.collection]: spec.select } : undefined;
    const api = records(this.ports.client, spec.collection);
    if (spec.kind === 'record') {
      const found = await api.get(spec.id, { ...(fields === undefined ? {} : { fields }), signal });
      return { value: deepFreeze({ data: found.document.data }), next: null };
    }
    const page = await api.list(
      {
        filter: spec.filter as never,
        ...(spec.sort === undefined ? {} : { sort: spec.sort as never }),
        page: { number: 1, size: spec.pageSize },
        ...(fields === undefined ? {} : { fields }),
      },
      { signal },
    );
    const rows = page.document.data;
    if (!Array.isArray(rows) || rows.length > spec.pageSize) {
      throw new TypeError('A source answered more rows than its page');
    }
    return { value: deepFreeze({ data: rows, meta: page.document.meta }), next: nextLink(page.document) };
  }

  /** The route of `module` with `key` that takes a `GET`, from the UI manifest, or null. */
  private findRoute(module: string, key: string): ModuleRouteRef | null {
    const routes = this.ports.moduleRoutes?.() ?? [];
    return (
      routes.find((route) => route.module === module && route.key === key && route.methods.includes('GET')) ?? null
    );
  }

  /** One `GET` of a module route as the caller: a JSON:API page, or a `ModuleRouteFailure`. */
  private async moduleRead(
    path: string,
    query: ReadonlyArray<readonly [string, string]>,
    signal: AbortSignal,
  ): Promise<{ data: unknown; meta: unknown; next: string | null }> {
    const answer = await this.ports.client.moduleRoute({
      method: 'GET',
      path,
      query,
      headers: { accept: JSON_API },
      signal,
      maxBodyBytes: MAX_MODULE_ANSWER_BYTES,
    });
    const document = parseDocument(answer.body);
    const media = (answer.headers.get('content-type') ?? '').split(';', 1)[0]?.trim().toLowerCase();
    if (answer.status < 200 || answer.status > 299) {
      throw new ModuleRouteFailure({ status: answer.status, code: firstCode(document) });
    }
    if (media !== JSON_API || !isRecord(document) || !Object.hasOwn(document, 'data')) {
      throw new ModuleRouteFailure({ status: answer.status, code: null });
    }
    return { data: document.data, meta: document.meta ?? null, next: nextLink(document) };
  }

  // ---- paging (kn-dev spec p4/16 G2) ------------------------------------------------------

  private readOf(name: string): Read | undefined {
    const key = this.entries.get(name)?.key;
    return key === null || key === undefined ? undefined : this.reads.get(key);
  }

  /** A failed module-route read's `error` member, `{status, code}`; null otherwise. */
  sourceError(name: string): unknown {
    const read = this.readOf(name);
    return read?.status === 'error' && isRecord(read.value) ? (read.value.error ?? null) : null;
  }

  /** Whether the source has a next page, and its state. */
  sourcePaging(name: string): SourcePaging {
    const read = this.readOf(name);
    return {
      more: read?.status === 'ready' && read.next !== null,
      loading: read?.paging === 'loading',
      failed: read?.paging === 'failed',
    };
  }

  /**
   * Reads the source's next page and appends its rows: the source's `data` grows and its `meta`
   * becomes the last page's. A second call while one runs does nothing.
   */
  loadMore(name: string): void {
    const read = this.readOf(name);
    if (
      !this.live ||
      read === undefined ||
      read.status !== 'ready' ||
      read.next === null ||
      read.paging === 'loading'
    ) {
      return;
    }
    const generation = this.generation;
    const link = read.next;
    const spec = read.spec;
    read.paging = 'loading';
    this.changed();
    const abort = new AbortController();
    const timer = setTimeout(() => abort.abort(), this.limits.sourceTimeoutMs);
    const page =
      spec.kind === 'module-route'
        ? this.moduleNext(spec.module, link, abort.signal)
        : this.ports.client
            .getLink<{ data?: unknown; meta?: unknown; links?: unknown }>(link, { signal: abort.signal })
            .then((response) => ({
              data: response.data.data,
              meta: response.data.meta ?? null,
              next: nextLink(response.data),
            }));
    page.then(
      (next) => {
        clearTimeout(timer);
        if (generation !== this.generation || this.reads.get(read.key) !== read) {
          return;
        }
        const before = isRecord(read.value) && Array.isArray(read.value.data) ? read.value.data : [];
        if (!Array.isArray(next.data)) {
          read.paging = 'failed';
        } else {
          read.value = deepFreeze({ ...(read.value as object), data: [...before, ...next.data], meta: next.meta });
          read.next = next.next;
          read.paging = 'idle';
        }
        this.changed();
      },
      () => {
        clearTimeout(timer);
        if (generation === this.generation && this.reads.get(read.key) === read) {
          read.paging = 'failed';
          this.changed();
        }
      },
    );
  }

  /** A module route's `links.next`: only a link below the same module's prefix is followed. */
  private moduleNext(
    module: string,
    link: string,
    signal: AbortSignal,
  ): Promise<{ data: unknown; meta: unknown; next: string | null }> {
    const { path, query } = splitLink(link);
    const prefix = `/${this.ports.client.slug}/modules/${module}`;
    if (path !== prefix && !path.startsWith(`${prefix}/`)) {
      return Promise.reject(new TypeError('A next link outside the module'));
    }
    return this.moduleRead(path, query, signal);
  }

  // ---- state a block writes ---------------------------------------------------------------

  /** An entry's current value; undefined when the view declares no such entry. */
  stateValue(name: string): unknown {
    return this.state.declared(name) ? this.state.values()[name] : undefined;
  }

  /** An entry's frozen schema; undefined when the view declares no such entry. */
  stateSchema(name: string): ValueSchema | undefined {
    return this.state.schemaOf(name);
  }

  /**
   * A view input's edit (kn-dev spec p6/06 C17): validates and commits one entry, as `setState`
   * would. `false` leaves the old value. Local to the page, so a preview writes too.
   */
  writeState(name: string, value: unknown): boolean {
    if (!this.live || !this.state.replace(name, value)) {
      return false;
    }
    this.changed();
    return true;
  }

  /**
   * Several entries in one commit (kn-dev spec p2/43 R32): every value is checked first, and
   * either all are written or none, so dependent sources read once.
   */
  writeStates(values: Readonly<Record<string, unknown>>): boolean {
    if (!this.live) {
      return false;
    }
    for (const [name, value] of Object.entries(values)) {
      const schema = this.state.schemaOf(name);
      if (schema === undefined || value === undefined || valueProblem(schema, value) !== null) {
        return false;
      }
    }
    for (const [name, value] of Object.entries(values)) {
      this.state.replace(name, value);
    }
    this.changed();
    return true;
  }

  /**
   * Refresh (kn-dev spec p2/43 R32): every source whose input binds one of `names` reads again,
   * even when no value changed. A read in flight is abandoned.
   */
  refreshState(names: readonly string[]): void {
    if (!this.live) {
      return;
    }
    const wanted = new Set(names);
    const keys = new Set<string>();
    for (const name of this.order) {
      const key = this.entries.get(name)?.key ?? null;
      const bound = sourceInputs(this.definition.sources[name])
        .filter(({ value }) => isBinding(value))
        .flatMap(({ value }) => bindingRefs(value))
        .some((ref) => ref.kind === 'state' && wanted.has(ref.name));
      if (bound && key !== null) {
        keys.add(key);
      }
    }
    for (const key of keys) {
      const read = this.reads.get(key);
      if (read !== undefined) {
        this.abandon(read);
        this.reads.delete(key);
      }
    }
    // Every source on a dropped read, bound or not, acquires again.
    for (const entry of this.entries.values()) {
      if (entry.key !== null && keys.has(entry.key)) {
        entry.key = null;
        entry.blocked = 'pending';
      }
    }
    this.changed();
  }

  // ---- nodes ------------------------------------------------------------------------------

  /** Strict boolean true mounts; pending shows chrome; anything else hides (spec p2/29 R11). */
  visibility(node: ViewDefinitionNode): 'show' | 'hide' | 'pending' | 'error' {
    if (node.visible === undefined || node.visible === true) {
      return 'show';
    }
    if (node.visible === false) {
      return 'hide';
    }
    const result = this.resolve(node.visible);
    if (result.kind === 'pending' || result.kind === 'error') {
      return result.kind;
    }
    return result.kind === 'value' && result.value === true ? 'show' : 'hide';
  }

  /** The consumer sources a mounted node reads: its props, text and action inputs. */
  sourcesOf(node: ViewDefinitionNode): readonly string[] {
    const refs: unknown[] = [];
    const collect = (value: unknown): void => {
      if (isBinding(value)) {
        refs.push(value);
      } else if (Array.isArray(value)) {
        value.forEach(collect);
      } else if (isRecord(value)) {
        Object.values(value).forEach(collect);
      }
    };
    if (node.kind === 'text') {
      collect(node.value);
    } else {
      collect(node.props);
      for (const list of Object.values(node.events)) {
        for (const id of list) {
          collect(this.definition.actions[id]);
        }
      }
    }
    const names = refs.flatMap((binding) => bindingRefs(binding)).filter((ref) => ref.kind === 'source');
    return [...new Set(names.map((ref) => ref.name))].filter((name) => !isControl(this.definition.sources[name]));
  }

  isDialogTarget(nodeId: string): boolean {
    return this.dialogTargets.has(nodeId);
  }

  dialogOpen(nodeId: string): boolean {
    return this.dialogs.has(nodeId);
  }

  closeDialog(nodeId: string): void {
    if (this.dialogs.delete(nodeId)) {
      this.changed();
    }
  }

  /** A form block's submit, for `submitForm`. `true` once the record is saved. */
  bindForm(nodeId: string, submit: () => Promise<boolean>): () => void {
    this.forms.set(nodeId, submit);
    return () => {
      this.forms.delete(nodeId);
    };
  }

  // ---- actions ----------------------------------------------------------------------------

  isPending(nodeId: string, event: string): boolean {
    return this.running.has(`${nodeId}\u0000${event}`);
  }

  actionFailure(nodeId: string): ActionFailure | undefined {
    return this.failures.get(nodeId)?.failure;
  }

  /** The user's activation of an event; a second one while the first runs does nothing. */
  dispatch(nodeId: string, event: string): Promise<void> {
    return this.runFrom(nodeId, event, 0);
  }

  /** The user's explicit Retry: the failed action once more, then the rest of the event. */
  retryAction(nodeId: string): Promise<void> {
    const failed = this.failures.get(nodeId);
    if (failed === undefined || !failed.failure.retryable) {
      return Promise.resolve();
    }
    return this.runFrom(nodeId, failed.event, failed.index);
  }

  dismissFailure(nodeId: string): void {
    if (this.failures.delete(nodeId)) {
      this.changed();
    }
  }

  private async runFrom(nodeId: string, event: string, start: number): Promise<void> {
    const node = this.nodes.get(nodeId);
    const pending = `${nodeId}\u0000${event}`;
    if (!this.live || node?.kind !== 'component' || this.running.has(pending)) {
      return;
    }
    const list = (node as ViewDefinitionComponentNode).events[event] ?? [];
    const generation = this.generation;
    this.running.add(pending);
    this.failures.delete(nodeId);
    this.changed();
    try {
      for (let index = start; index < list.length; index += 1) {
        const action = this.definition.actions[list[index] as string] as ViewDefinitionAction;
        const failure = await this.run(action, generation);
        if (generation !== this.generation) {
          return;
        }
        if (failure === 'stop') {
          return;
        }
        if (failure !== null) {
          this.failures.set(nodeId, { failure, event, index });
          return;
        }
      }
    } finally {
      if (generation === this.generation) {
        this.running.delete(pending);
        this.changed();
      }
    }
  }

  private inputsOf(values: Readonly<Record<string, unknown>> | undefined): Record<string, unknown> | null {
    const resolved: Record<string, unknown> = {};
    for (const [name, value] of Object.entries(values ?? {})) {
      const result = this.resolve(value);
      if (result.kind !== 'value') {
        return null;
      }
      resolved[name] = result.value;
    }
    return resolved;
  }

  /** One action: `null` on success, `'stop'` when a form kept its own errors or the user cancelled, else the failure. */
  private async run(action: ViewDefinitionAction, generation: number): Promise<ActionFailure | 'stop' | null> {
    switch (action.kind) {
      case 'setState': {
        const value = this.resolve(action.value);
        const committed = value.kind === 'value' && this.state.replace(action.name, value.value);
        return committed ? null : { code: 'VIEW_STATE_INVALID', retryable: false };
      }
      case 'navigate': {
        if (this.ports.inert !== undefined) {
          this.ports.inert('navigate');
          return null;
        }
        const params = this.inputsOf(action.params);
        if (params === null || Object.values(params).some((value) => typeof value !== 'string')) {
          return { code: 'VIEW_ACTION_UNRESOLVED', retryable: false };
        }
        this.ports.navigate(action.routeId, params as Record<string, string>);
        return null;
      }
      case 'openDialog':
        this.dialogs.add(action.nodeId);
        return null;
      case 'closeDialog':
        this.dialogs.delete(action.nodeId);
        return null;
      case 'toast': {
        const message = this.resolve(action.message);
        if (message.kind !== 'value' || typeof message.value !== 'string') {
          return { code: 'VIEW_ACTION_UNRESOLVED', retryable: false };
        }
        this.ports.toast(message.value, action.severity);
        return null;
      }
      case 'submitForm': {
        if (this.ports.inert !== undefined) {
          this.ports.inert('submitForm');
          return null;
        }
        const submit = this.forms.get(action.nodeId);
        if (submit === undefined) {
          return { code: 'VIEW_ACTION_UNRESOLVED', retryable: false };
        }
        try {
          return (await submit()) ? null : 'stop';
        } catch {
          return { code: 'VIEW_ACTION_FAILED', retryable: false };
        }
      }
      case 'invoke': {
        if (this.ports.inert !== undefined) {
          this.ports.inert('invoke');
          return null;
        }
        const handler = this.handlerOf(action);
        if (handler === undefined) {
          return { code: 'VIEW_ADAPTER_UNAVAILABLE', retryable: false };
        }
        const input = this.inputsOf(action.input);
        if (input === null) {
          return { code: 'VIEW_ACTION_UNRESOLVED', retryable: false };
        }
        const context: ViewAdapterContext = {
          client: this.ports.client,
          confirm: (prompt) => this.ports.confirm?.(prompt) ?? Promise.resolve(false),
          reread: () => {
            if (generation === this.generation) {
              this.reread();
            }
          },
        };
        try {
          return (await handler(input, context)) === ADAPTER_CANCELLED ? 'stop' : null;
        } catch (error) {
          if (generation !== this.generation) {
            return null;
          }
          // Never retried here: an ambiguous answer may mean the effect happened.
          return error instanceof ViewActionRefusal ? error.failure : { code: 'VIEW_ACTION_FAILED', retryable: true };
        }
      }
    }
  }

  /**
   * The handler of an `invoke`: a fixed table's entry, or for `module` the adapter's answer for
   * any operation whose first segment is not first-party (kn-dev spec p6/06 C15).
   */
  private handlerOf(action: Extract<ViewDefinitionAction, { kind: 'invoke' }>): ViewAdapter | undefined {
    const adapters = this.ports.adapters;
    if (action.adapter === 'module') {
      const first = action.operation.split('.', 1)[0] as string;
      return FIRST_PARTY.has(first) ? undefined : adapters?.module?.(action.operation);
    }
    const table = adapters?.[action.adapter];
    return table !== undefined && Object.hasOwn(table, action.operation) ? table[action.operation] : undefined;
  }
}

/**
 * A `module-route` input as sent (kn-dev spec p4/16 G1): a path param is a non-empty string with
 * no `/`; a query value a non-empty string, or a number or boolean as text. A query value of
 * `null` or `''` leaves its parameter out (`inputOf`); anything else is `null`, which leaves the
 * source missing.
 */
function routeValue(pointer: string, value: unknown): string | null {
  if (pointer.startsWith('/params/')) {
    return typeof value === 'string' && value !== '' && !value.includes('/') ? value : null;
  }
  if (typeof value === 'number' && Number.isFinite(value)) {
    return String(value);
  }
  if (typeof value === 'boolean') {
    return String(value);
  }
  return typeof value === 'string' && value !== '' ? value : null;
}

function moduleRouteSpec(
  source: Extract<ViewDefinitionSource, { kind: 'module-route' }>,
  inputs: Map<string, unknown>,
): ReadSpec {
  const params = (source.params ?? []).map((_, index) => String(inputs.get(`/params/${index}`)));
  const query: (readonly [string, string])[] = Object.keys(source.query ?? {})
    .filter((name) => inputs.has(`/query/${name}`))
    .sort()
    .map((name) => [name, String(inputs.get(`/query/${name}`))] as const);
  if (source.pageSize !== undefined) {
    query.push(['page[size]', String(source.pageSize)]);
  }
  return {
    kind: 'module-route',
    module: source.module,
    route: source.route,
    params,
    query,
    pageSize: source.pageSize,
  };
}

/**
 * `/{slug}/modules/<module>` and the route's path, each `*` segment the next param, encoded. The
 * source's check made the counts equal; a short list leaves no `*` in a request.
 */
function routePath(slug: string, route: ModuleRouteRef, params: readonly string[]): string {
  let index = 0;
  const below = route.path === '/' ? '' : route.path;
  const filled = below
    .split('/')
    .map((segment) => (segment === '*' ? encodeURIComponent(params[index++] ?? '') : segment))
    .join('/');
  return `/${slug}/modules/${route.module}${filled}`;
}

function parseDocument(body: ArrayBuffer): unknown {
  try {
    return body.byteLength === 0 ? null : JSON.parse(new TextDecoder().decode(body));
  } catch {
    return null;
  }
}

function firstCode(document: unknown): string | null {
  const errors = isRecord(document) && Array.isArray(document.errors) ? document.errors : [];
  const first: unknown = errors[0];
  const code = isRecord(first) ? first.code : undefined;
  return typeof code === 'string' && /^[A-Z][A-Z0-9_]{0,99}$/.test(code) ? code : null;
}

/** A document's `links.next`: a string link, or a link object's `href`. */
function nextLink(document: unknown): string | null {
  const links = isRecord(document) && isRecord(document.links) ? document.links : null;
  const next = links?.next;
  if (typeof next === 'string' && next !== '') {
    return next;
  }
  return isRecord(next) && typeof next.href === 'string' && next.href !== '' ? next.href : null;
}

/** A link's path and query: a path-absolute link, or an absolute one (the client checks its origin). */
function splitLink(link: string): { path: string; query: (readonly [string, string])[] } {
  const url = new URL(link, 'https://link.invalid');
  return { path: url.pathname, query: [...url.searchParams.entries()] };
}

function recordSpec(source: Extract<ViewDefinitionSource, { kind: 'record' }>, inputs: Map<string, unknown>): ReadSpec {
  return {
    kind: 'record',
    collection: source.collection,
    select: source.select,
    id: String(inputs.get('/id')),
  };
}

function aggregateSpec(
  source: Extract<ViewDefinitionSource, { kind: 'aggregate' }>,
  inputs: Map<string, unknown>,
  timeZone: string,
): ReadSpec {
  const filter: Record<string, Record<string, unknown>> = {};
  for (const [field, operations] of Object.entries(source.filter ?? {})) {
    filter[field] = Object.fromEntries(
      Object.keys(operations).map((operator) => [operator, inputs.get(`/filter/${field}/${operator}`)]),
    );
  }
  const bucket = source.timeBucket === undefined ? undefined : String(inputs.get('/timeBucket'));
  const measures: Partial<Record<AggregateMeasure, readonly string[]>> = {};
  for (const measure of AGGREGATE_MEASURES) {
    const named = source[measure];
    if (named !== undefined) {
      measures[measure] = named;
    }
  }
  return {
    kind: 'aggregate',
    collection: source.collection,
    groupBy: source.groupBy ?? [],
    timeBucket: bucket,
    measures,
    filter,
    // The zone is part of the read only when a bucket uses it (R10).
    timeZone: bucket === undefined ? '' : timeZone,
  };
}

function querySpec(source: ViewDefinitionQuerySource, inputs: Map<string, unknown>): ReadSpec {
  const filter: Record<string, Record<string, unknown>> = {};
  for (const [field, operations] of Object.entries(source.filter ?? {})) {
    filter[field] = Object.fromEntries(
      Object.keys(operations).map((operator) => [operator, inputs.get(`/filter/${field}/${operator}`)]),
    );
  }
  return {
    kind: 'query',
    collection: source.collection,
    select: source.select,
    filter,
    sort: source.sort,
    pageSize: source.pageSize,
  };
}
