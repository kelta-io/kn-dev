/**
 * The view app's catalog (kn-dev spec p8/08 R9): `@kn/blocks`' compiled runtime catalog with the
 * `web` renderer and no `bundle: setup` block, minus the excluded blocks (`excluded.ts`). Two
 * forms of one list: the compiled entries the core loads (`props`, event names), and the
 * `components` record shape kn-mcp's checker reads with `Descriptor::from_record` (`propsSchema`,
 * `placements`, events as `{name}`), written to `built/catalog.json` and kn-protocol
 * `ui/mcp-view/catalog.json`.
 */
import compiled from '@kn/blocks/view-runtime/compiled.json' with { type: 'json' };
import { EXCLUDED } from './excluded.ts';

/** One entry of `@kn/blocks`' `view-runtime/compiled.json`. */
export interface CompiledEntry {
  readonly key: string;
  readonly version: string;
  readonly bundle: string | null;
  readonly surface: string | null;
  readonly renderers: readonly string[] | null;
  readonly stateInit?: string;
  readonly framesPage?: boolean;
  readonly props: unknown;
  readonly slots: readonly Readonly<Record<string, unknown>>[];
  readonly events: readonly string[];
  readonly a11y: { readonly pattern: string };
}

/** The runtime catalog the build reads. */
export const COMPILED: readonly CompiledEntry[] = compiled as unknown as CompiledEntry[];

/** Whether the view app draws `entry`. */
export function kept(entry: CompiledEntry): boolean {
  return (
    entry.bundle !== 'setup' &&
    (entry.renderers === null || entry.renderers.includes('web')) &&
    !Object.hasOwn(EXCLUDED, entry.key)
  );
}

/** The compiled entries the View's core loads. */
export function coreCatalog(entries: readonly CompiledEntry[] = COMPILED): CompiledEntry[] {
  return entries.filter(kept);
}

/** One entry in `Descriptor::from_record`'s shape (kn-core `core-views` `catalog.rs`). */
export interface CatalogRecord {
  readonly key: string;
  readonly version: string;
  readonly placements: readonly string[];
  readonly surface?: string;
  readonly renderers?: readonly string[];
  readonly stateInit?: string;
  readonly propsSchema: unknown;
  readonly events: readonly { readonly name: string }[];
  readonly slots: readonly Readonly<Record<string, unknown>>[];
}

/** The catalog kn-mcp checks a definition against: every kept entry, placed `view`. */
export function catalogRecords(entries: readonly CompiledEntry[] = COMPILED): CatalogRecord[] {
  return coreCatalog(entries).map((entry) => ({
    key: entry.key,
    version: entry.version,
    // compiled.json holds the `view`-placed components only.
    placements: ['view'],
    ...(entry.surface === null ? {} : { surface: entry.surface }),
    ...(entry.renderers === null ? {} : { renderers: entry.renderers }),
    ...(entry.stateInit === undefined ? {} : { stateInit: entry.stateInit }),
    propsSchema: entry.props,
    events: entry.events.map((name) => ({ name })),
    slots: entry.slots.map(({ name, multiple, accepts, conditional }) => ({
      name,
      multiple,
      ...(conditional === undefined ? {} : { conditional }),
      ...(accepts === undefined ? {} : { accepts }),
    })),
  }));
}

/** Canonical pretty JSON: two-space indent, keys sorted, a final newline. */
export function canonicalJson(value: unknown): string {
  const sort = (item: unknown): unknown => {
    if (Array.isArray(item)) return item.map(sort);
    if (item === null || typeof item !== 'object') return item;
    return Object.fromEntries(
      Object.keys(item as object)
        .sort()
        .map((name) => [name, sort((item as Record<string, unknown>)[name])]),
    );
  };
  return `${JSON.stringify(sort(value), null, 2)}\n`;
}
