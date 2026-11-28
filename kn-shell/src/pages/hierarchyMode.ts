// A `kn.record-list` route's deprecated `hierarchy` prop (kn-dev spec p2/42 C5; it was p2/22 →
// Hierarchy): the presentation the route's data asks for, mapped onto the `kn.tree` block. The
// shell never chooses it by a route, view or collection name (rule 0). The prop goes one minor
// after `kn.record-list` 1.8.0, once the seeded data migration moves the route rows to views.
import type { TreeLevel } from '@kn/blocks';
import type { PageProps } from '../router/params.ts';
import type { RouteTarget } from '../router/targets.ts';

export type HierarchyMode = 'tree' | 'scoped';

/** The `hierarchy` prop when it is one of the two modes; anything else is a plain list. */
export function hierarchyMode(props: PageProps): HierarchyMode | null {
  return props.hierarchy === 'tree' || props.hierarchy === 'scoped' ? props.hierarchy : null;
}

/** Which tree a route shows: its `tree` (a `ui-hierarchies` name), else the one rooted at `collection`. */
export interface HierarchyRef {
  readonly tree: string | null;
  readonly collection: string;
  readonly title: string | null;
}

/** A tree route's reference, from its literal params; null when `collection` is not a literal. */
export function hierarchyRef(params: PageProps): HierarchyRef | null {
  const { collection, tree, title } = params;
  if (typeof collection !== 'string') return null;
  return {
    collection,
    tree: typeof tree === 'string' && tree !== '' ? tree : null,
    title: typeof title === 'string' ? title : null,
  };
}

/**
 * The app home's tree, which the app chrome keeps beside every app page (R10): the home target is
 * `kn.record-list` with `hierarchy: tree` and a literal `collection`. Else null.
 */
export function homeHierarchy(target: RouteTarget): HierarchyRef | null {
  if (target.kind !== 'component' || target.ref !== 'kn.record-list') return null;
  return hierarchyMode(target.params) === 'tree' ? hierarchyRef(target.params) : null;
}

export interface HierarchyRow {
  readonly name: string;
  readonly displayName: string;
  readonly levels: readonly TreeLevel[];
}

/** The `ui-hierarchies` row a reference names: by `tree`, else the first whose root level reads `collection`. */
export function treeFor(rows: readonly HierarchyRow[], ref: HierarchyRef): HierarchyRow | null {
  if (ref.tree !== null) return rows.find((row) => row.name === ref.tree) ?? null;
  return rows.find((row) => row.levels[0]?.collection === ref.collection) ?? null;
}

export interface ScopeFilter {
  readonly field: string;
  readonly op: 'eq' | 'descendantOf';
  readonly value: string;
}

/**
 * A scoped list's filter (R9): the records of `collection` under the selected node. A later level
 * of that collection tied to the selected node's level filters its tie by `eq`; the selected
 * node's own level, when it recurses, filters its self lookup by `descendantOf`. Null: the
 * selection does not scope this list.
 */
export function scopeFilter(
  levels: readonly TreeLevel[],
  collection: string,
  selected: { readonly level: string; readonly id: string } | null,
): ScopeFilter | null {
  if (selected === null) return null;
  for (const level of levels) {
    if (level.collection !== collection) continue;
    if (level.parent?.level === selected.level) return { field: level.parent.field, op: 'eq', value: selected.id };
    if (level.key === selected.level && level.recursive !== undefined)
      return { field: level.recursive, op: 'descendantOf', value: selected.id };
  }
  return null;
}
