/* tslint:disable */
/* eslint-disable */

/**
 * One workspace's core (R36).
 */
export class UiCore {
    free(): void;
    [Symbol.dispose](): void;
    /**
     * The default record page of a collection definition (the `attributes` of
     * `/api/collection-definitions/{name}`, as JSON) as a `view.v1` definition, as JSON, at the
     * served catalog's versions (ops/ui-ledger R23: the page builder's start). `body` is `fields`
     * or `generated`. Pure: it touches no session.
     */
    defaultRecordView(definition: string, body: string): string;
    /**
     * Fills a view template (the row's `definition`, as JSON) of `kind` (`view` or
     * `detail.page`) against a collection definition (as for `defaultRecordView`): the JSON of
     * `{definition, omitted}` or `{unavailable, omitted}` (kn-dev spec p8/33 R7). Pure.
     */
    fillViewTemplate(template: string, kind: string, collection: string): string;
    /**
     * Handles one `core-input.v1` document at `now` (an RFC 3339 instant; absent, the context's)
     * and answers `{patches, effects}`.
     */
    handle(input: string, now?: string | null): string;
    /**
     * Pasted HTML as a canonical `rich-text.v1` document, as JSON (R49).
     */
    importHtml(html: string): string;
    /**
     * A web path to `{route, params}` or `{notFound: true}`, as JSON (R36).
     */
    matchRoute(path: string): string;
    /**
     * A core for the compiled catalog (an array of entries), the UI manifest and R10's context,
     * formatting through `locale` (R11); without one, the fixture locale (R52). The manifest's
     * `principal` carries `id` and, for a binding, `orgNode` (kn-dev spec p9/13 R5), which the core
     * binds `{"$user": "orgNode"}` to; the boundary passes both through unread.
     */
    constructor(catalog: string, manifest: string, context: string, locale?: any | null);
    /**
     * The workspace's look (R50, `theme.apply`'s `resolved`) as JSON: what the host draws at start.
     */
    theme(): string;
    /**
     * The current tree of `session`, as JSON, for a host that mounts late.
     */
    tree(session: string): string | undefined;
}

/**
 * The geometry of a `kn.chart` model at a size, as JSON (kn-dev spec p11/04 R31): the plot, ticks,
 * marks and paths. Pure: it needs no core.
 */
export function chartGeometry(model: string, width: number, height: number): string;

/**
 * Which charts fit a data set of `shape`, best first, as JSON (kn-dev spec p11/04 R23).
 */
export function chartSuggest(shape: string): string;

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_uicore_free: (a: number, b: number) => void;
    readonly chartGeometry: (a: number, b: number, c: number, d: number) => [number, number, number, number];
    readonly chartSuggest: (a: number, b: number) => [number, number, number, number];
    readonly uicore_defaultRecordView: (a: number, b: number, c: number, d: number, e: number) => [number, number, number, number];
    readonly uicore_fillViewTemplate: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number, number];
    readonly uicore_handle: (a: number, b: number, c: number, d: number, e: number) => [number, number, number, number];
    readonly uicore_importHtml: (a: number, b: number, c: number) => [number, number];
    readonly uicore_matchRoute: (a: number, b: number, c: number) => [number, number];
    readonly uicore_new: (a: number, b: number, c: number, d: number, e: number, f: number, g: number) => [number, number, number];
    readonly uicore_theme: (a: number) => [number, number];
    readonly uicore_tree: (a: number, b: number, c: number) => [number, number];
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
    readonly __wbindgen_exn_store: (a: number) => void;
    readonly __externref_table_alloc: () => number;
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __externref_table_dealloc: (a: number) => void;
    readonly __wbindgen_start: () => void;
}

export type SyncInitInput = BufferSource | WebAssembly.Module;

/**
 * Instantiates the given `module`, which can either be bytes or
 * a precompiled `WebAssembly.Module`.
 *
 * @param {{ module: SyncInitInput }} module - Passing `SyncInitInput` directly is deprecated.
 *
 * @returns {InitOutput}
 */
export function initSync(module: { module: SyncInitInput } | SyncInitInput): InitOutput;

/**
 * If `module_or_path` is {RequestInfo} or {URL}, makes a request and
 * for everything else, calls `WebAssembly.instantiate` directly.
 *
 * @param {{ module_or_path: InitInput | Promise<InitInput> }} module_or_path - Passing `InitInput` directly is deprecated.
 *
 * @returns {Promise<InitOutput>}
 */
export default function __wbg_init (module_or_path?: { module_or_path: InitInput | Promise<InitInput> } | InitInput | Promise<InitInput>): Promise<InitOutput>;
