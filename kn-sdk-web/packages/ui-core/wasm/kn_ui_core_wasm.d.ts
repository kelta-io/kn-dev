/* tslint:disable */
/* eslint-disable */

/**
 * One workspace's core (R36).
 */
export class UiCore {
    free(): void;
    [Symbol.dispose](): void;
    /**
     * Handles one `core-input.v1` document at `now` (an RFC 3339 instant; absent, the context's)
     * and answers `{patches, effects}`.
     */
    handle(input: string, now?: string | null): string;
    /**
     * A core for the compiled catalog (an array of entries), the UI manifest and R10's context.
     */
    constructor(catalog: string, manifest: string, context: string);
    /**
     * The current tree of `session`, as JSON, for a host that mounts late.
     */
    tree(session: string): string | undefined;
}

export type InitInput = RequestInfo | URL | Response | BufferSource | WebAssembly.Module;

export interface InitOutput {
    readonly memory: WebAssembly.Memory;
    readonly __wbg_uicore_free: (a: number, b: number) => void;
    readonly uicore_handle: (a: number, b: number, c: number, d: number, e: number) => [number, number, number, number];
    readonly uicore_new: (a: number, b: number, c: number, d: number, e: number, f: number) => [number, number, number];
    readonly uicore_tree: (a: number, b: number, c: number) => [number, number];
    readonly __wbindgen_externrefs: WebAssembly.Table;
    readonly __wbindgen_malloc: (a: number, b: number) => number;
    readonly __wbindgen_realloc: (a: number, b: number, c: number, d: number) => number;
    readonly __wbindgen_free: (a: number, b: number, c: number) => void;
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
