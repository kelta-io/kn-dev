/**
 * One workspace's core on the web (kn-dev spec p2/46 R16, R36): the driver over the WASM, one
 * `TreeStore` per open session. A renderer opens a session, reads its store and sends events; it
 * never sees an effect. Sessions are the core's (`s<n>`), learnt from the open's own patch.
 */
import type { ChartGeometry, ChartShape, ChartSuggestion } from './chart.ts';
import { type CoreHandle, createDriver, type Driver } from './driver.ts';
import type { Host, RouteHistory } from './host/index.ts';
import { TreeStore } from './store.ts';
import type { CoreInput, RenderPatch, RenderTree } from './types.ts';

export type OpenTarget =
  | {
      readonly view: string;
      readonly params?: Readonly<Record<string, string>>;
      readonly query?: Readonly<Record<string, string>>;
    }
  | {
      readonly route: string;
      readonly params?: Readonly<Record<string, string>>;
      readonly query?: Readonly<Record<string, string>>;
    }
  | {
      readonly component: { readonly key: string; readonly props: Readonly<Record<string, unknown>> };
      readonly params?: Readonly<Record<string, string>>;
      readonly query?: Readonly<Record<string, string>>;
    }
  | {
      /**
       * A saved report's page (kn-dev spec p11/02 R34): the core reads the report and runs it.
       * `draft` is one of the caller's drafts, by id (kn-dev spec p11/03 R41); `given` a page the
       * host already has, with the report's id or its definition (R6): nothing is read before the run.
       */
      readonly reportPage:
        | { readonly id: string }
        | { readonly draft: string }
        | {
            /**
             * A report on another page (kn-dev spec p11/07 R1): one run and nothing else, and no address.
             * The block's model gives it whole.
             */
            readonly embed: {
              readonly id: string;
              readonly parameters: Readonly<Record<string, unknown>>;
              readonly blocks?: readonly string[];
              readonly compact?: boolean;
              readonly inputs?: boolean;
              readonly maxAgeSeconds?: number;
            };
          }
        | {
            readonly given: {
              readonly page: Readonly<Record<string, unknown>>;
              readonly parameters?: Readonly<Record<string, unknown>>;
              /** Figures the host already has (`report-result.v1`): nothing runs before a change. */
              readonly result?: Readonly<Record<string, unknown>>;
            } & ({ readonly id: string } | { readonly definition: Readonly<Record<string, unknown>> });
          };
      readonly params?: Readonly<Record<string, string>>;
      readonly query?: Readonly<Record<string, string>>;
    }
  | {
      /** An unsaved draft (the builder's preview, kn-dev spec p2/35 R15): a `view.v1` definition. */
      readonly definition: Readonly<Record<string, unknown>>;
      readonly name?: string;
      readonly area?: 'app' | 'setup';
      readonly params?: Readonly<Record<string, string>>;
      /** The author's unsaved copy, over the manifest's messages for this session only. */
      readonly messages?: Readonly<Record<string, string | Readonly<Record<string, string>>>>;
    }
  | {
      /**
       * A collection's default record page (kn-dev spec ops/ui-ledger R23): the core reads the
       * collection's definition and opens the page it builds of it, named
       * `default.record.<collection>`. A `404` is the root's not-found; any other failure its
       * retryable `VIEW_UNAVAILABLE`.
       */
      readonly recordPage: { readonly collection: string };
      readonly params: { readonly collection: string; readonly id: string } & Readonly<Record<string, string>>;
      /** The page's address query, as for a view (kn-dev spec p8/28 R14a). */
      readonly query?: Readonly<Record<string, string>>;
      readonly area?: 'app' | 'setup';
    };

/** The core's pure exports beside `handle` (the WASM's `UiCore`). */
export interface CoreExports {
  tree?(session: string): string | undefined;
  /** The default record page of a definition's attributes, as JSON; `body` is `fields` or `generated`. */
  defaultRecordView?(definition: string, body: string): string;
  /** A view template filled against a definition's attributes, as JSON (kn-dev spec p8/33 R7). */
  fillViewTemplate?(template: string, kind: string, definition: string): string;
  /** A chart model's pixels at a size, as JSON (kn-dev spec p11/04 R31). */
  chartGeometry?(model: string, width: number, height: number): string;
  /** The charts that fit a data set, as JSON (kn-dev spec p11/04 R23). */
  chartSuggest?(shape: string): string;
}

/** What a fill left out: a node whose selector or optional block gave nothing. */
export interface TemplateOmission {
  readonly id?: string;
  readonly reason: 'selector' | 'component';
  readonly selector?: string;
  readonly component?: string;
}

/** A filled view template (kn-dev spec p8/33 R7): exactly one of `definition` and `unavailable`. */
export interface ViewTemplateFill {
  readonly definition?: Record<string, unknown>;
  readonly unavailable?: { readonly reason: 'component' | 'root'; readonly component?: string };
  readonly omitted: readonly TemplateOmission[];
}

export interface OpenOptions {
  readonly sizeClass?: 'compact' | 'regular' | 'wide';
  readonly area?: 'app' | 'setup';
  readonly preview?: boolean;
  /** A session that never writes (kn-dev spec p8/10 R14): set by a host that must only read. */
  readonly readOnly?: boolean;
  /**
   * The view is the page, not a part of one (kn-dev spec p8/35 R7): the core puts its content in the
   * page's frame. A slot, a dialog, the setup area and an embedding host leave it out.
   */
  readonly page?: boolean;
}

export interface CoreRuntimeOptions {
  readonly core: CoreHandle & CoreExports;
  readonly host: Host;
  readonly now?: () => string;
}

export class CoreRuntime {
  private readonly driver: Driver;
  private readonly stores = new Map<string, TreeStore>();
  private readonly inertListeners = new Map<string, (action: string) => void>();
  private readonly queryListeners = new Map<
    string,
    (query: Readonly<Record<string, string>>, history?: RouteHistory) => void
  >();
  private readonly core: CoreRuntimeOptions['core'];

  constructor(options: CoreRuntimeOptions) {
    this.core = options.core;
    this.driver = createDriver({
      core: options.core,
      host: options.host,
      onPatch: (patch) => this.patch(patch),
      ...(options.now === undefined ? {} : { now: options.now }),
    });
  }

  /**
   * The default record page of a collection definition (the `attributes` of
   * `/api/collection-definitions/{name}`) as a `view.v1` definition at the served catalog's
   * versions (kn-dev spec ops/ui-ledger R23): the page builder's start (`body: 'fields'`, each
   * field placed) or the page a collection gets with no view (`'generated'`). One copy, the core's,
   * for every renderer. Throws when the core cannot build it (a key its catalog lacks).
   */
  defaultRecordView(definition: unknown, body: 'fields' | 'generated' = 'fields'): Record<string, unknown> {
    if (this.core.defaultRecordView === undefined) throw new Error('ui core: no defaultRecordView');
    return JSON.parse(this.core.defaultRecordView(JSON.stringify(definition), body)) as Record<string, unknown>;
  }

  /**
   * A view template's `definition` (`view-template.v1`) filled against a collection definition
   * (the `attributes` of `/api/collection-definitions/{name}`) at the served catalog's versions
   * (kn-dev spec p8/33 R7): the filled definition, or why the template is unavailable, and what
   * was left out. One copy, the core's.
   */
  fillViewTemplate(template: unknown, kind: 'view' | 'detail.page', definition: unknown): ViewTemplateFill {
    if (this.core.fillViewTemplate === undefined) throw new Error('ui core: no fillViewTemplate');
    return JSON.parse(
      this.core.fillViewTemplate(JSON.stringify(template), kind, JSON.stringify(definition)),
    ) as ViewTemplateFill;
  }

  /** The pixels of a `kn.chart` model at a size (kn-dev spec p11/04 R31): one copy, `kn-chart`'s. */
  chartGeometry(model: unknown, size: { readonly width: number; readonly height: number }): ChartGeometry {
    if (this.core.chartGeometry === undefined) throw new Error('ui core: no chartGeometry');
    return JSON.parse(this.core.chartGeometry(JSON.stringify(model), size.width, size.height)) as ChartGeometry;
  }

  /** The charts that fit a data set of `shape`, best first (kn-dev spec p11/04 R23). */
  chartSuggest(shape: ChartShape): ChartSuggestion {
    if (this.core.chartSuggest === undefined) throw new Error('ui core: no chartSuggest');
    return JSON.parse(this.core.chartSuggest(JSON.stringify(shape))) as ChartSuggestion;
  }

  /**
   * The report an open `{reportPage: {given}}` session draws changed (kn-dev spec p11/04 R20): the
   * reader's values, the blocks' state and, when only the layout changed, the figures stay.
   */
  reportDefinition(
    session: string,
    page: Readonly<Record<string, unknown>>,
    definition: Readonly<Record<string, unknown>>,
  ): void {
    if (this.stores.has(session)) {
      this.driver.send({ kind: 'reportDefinition', session, page, definition } as unknown as CoreInput);
    }
  }

  /** Opens a session and answers its id and store; the store already holds the first tree. */
  open(target: OpenTarget, options: OpenOptions = {}): { readonly session: string; readonly store: TreeStore } {
    const input = { kind: 'open', target, ...options } as unknown as CoreInput;
    const known = new Set(this.stores.keys());
    const output = this.driver.send(input);
    const first = (output.patches as RenderPatch[]).find((patch) => !known.has(patch.session));
    const session = first?.session;
    if (session === undefined) throw new Error('ui core: the open drew no tree');
    const store = this.stores.get(session) as TreeStore;
    return { session, store };
  }

  store(session: string): TreeStore | undefined {
    return this.stores.get(session);
  }

  /** A renderer's event on `node`, at the store's generation (R29, R34). */
  event(session: string, node: string, name: string, payload?: unknown): void {
    const store = this.stores.get(session);
    if (store === undefined) return;
    this.driver.send({
      kind: 'event',
      session,
      generation: store.generation,
      node,
      name,
      ...(payload === undefined ? {} : { payload }),
    } as unknown as CoreInput);
  }

  /** Hears a preview session's actions that did not run (p2/35 R15); the returned function stops it. */
  onInert(session: string, listener: (action: string) => void): () => void {
    this.inertListeners.set(session, listener);
    return () => {
      if (this.inertListeners.get(session) === listener) this.inertListeners.delete(session);
    };
  }

  /** The host's `inert` effect, handed to the session's listener. */
  inert(session: string, action: string): void {
    this.inertListeners.get(session)?.(action);
  }

  /** Hears a session's lists write their address query (p8/34 R2); the returned function stops it. */
  onRouteQuery(
    session: string,
    listener: (query: Readonly<Record<string, string>>, history?: RouteHistory) => void,
  ): () => void {
    this.queryListeners.set(session, listener);
    return () => {
      if (this.queryListeners.get(session) === listener) this.queryListeners.delete(session);
    };
  }

  /** The host's `routeQuery` effect, handed to the session's listener. */
  writeQuery(session: string, query: Readonly<Record<string, string>>, history?: RouteHistory): void {
    this.queryListeners.get(session)?.(query, history);
  }

  /** The address changed and the core did not cause it (p8/34 R3). */
  routeQuery(session: string, query: Readonly<Record<string, string>>): void {
    if (this.stores.has(session)) this.driver.send({ kind: 'routeQuery', session, query } as unknown as CoreInput);
  }

  close(session: string): void {
    this.queryListeners.delete(session);
    this.inertListeners.delete(session);
    if (!this.stores.has(session)) return;
    this.driver.send({ kind: 'close', session } as unknown as CoreInput);
    this.stores.delete(session);
  }

  resize(session: string, sizeClass: 'compact' | 'regular' | 'wide'): void {
    if (this.stores.has(session)) this.driver.send({ kind: 'resize', session, sizeClass } as unknown as CoreInput);
  }

  /** Any other input: `context`, `manifest`, `realtime`. */
  send(input: CoreInput): void {
    this.driver.send(input);
  }

  dispose(): void {
    this.driver.dispose();
    this.stores.clear();
  }

  private patch(patch: RenderPatch): void {
    let store = this.stores.get(patch.session);
    if (store === undefined) {
      store = new TreeStore(patch.session);
      this.stores.set(patch.session, store);
      // A session's first patch replaces `$root`; a late host takes the whole tree.
      const whole = this.core.tree?.(patch.session);
      if (
        whole !== undefined &&
        !(patch.ops as unknown as { id?: string; op: string }[]).some((op) => op.id === '$root' && op.op === 'replace')
      ) {
        store.reset(JSON.parse(whole) as RenderTree);
        return;
      }
    }
    store.apply(patch);
  }
}
