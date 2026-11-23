// A `kn.record-list` route's `hierarchy` prop (kn-dev spec p2/22 → Hierarchy): the presentation the
// route's data asks for. The shell never chooses it by a route, view or collection name (rule 0).
import type { PageProps } from '../router/params.ts';
import type { RouteTarget } from '../router/targets.ts';

export type HierarchyMode = 'tree' | 'scoped';

/** The `hierarchy` prop when it is one of the two modes; anything else is a plain list. */
export function hierarchyMode(props: PageProps): HierarchyMode | null {
  return props.hierarchy === 'tree' || props.hierarchy === 'scoped' ? props.hierarchy : null;
}

/**
 * The app home's hierarchy, which the app chrome keeps beside every app page: the home target is
 * `kn.record-list` with `hierarchy: tree` and a literal `collection`. Else null.
 */
export function homeHierarchy(target: RouteTarget): { collection: string; title: string } | null {
  if (target.kind !== 'component' || target.ref !== 'kn.record-list') return null;
  const { collection, title } = target.params;
  if (hierarchyMode(target.params) !== 'tree' || typeof collection !== 'string') return null;
  return { collection, title: typeof title === 'string' ? title : 'Hierarchy' };
}
