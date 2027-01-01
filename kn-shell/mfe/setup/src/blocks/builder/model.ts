// The view builder's model (spec p2/35): pure edits of a `ui-views` definition. Nothing here reads
// the catalog or validates: the server's validator is the only one (R9). The tree edits and the undo
// steps are the stage's, which the report builder edits with too (kn-dev spec p11/04 R24).
import { type Located, type EditHistory as Steps, walk } from '@kn/blocks/design';
import type { ViewDefinition } from '@kn/sdk';

export {
  type BuilderNode,
  COALESCE_MS,
  type ComponentNode,
  commit,
  duplicateNode,
  insertNode,
  isWithin,
  type Located,
  locate,
  moveNode,
  newComponent,
  newNodeId,
  outPlace,
  type Place,
  redo,
  removeNode,
  siblingPlace,
  startHistory,
  UNDO_DEPTH,
  undo,
  updateNode,
  walk,
} from '@kn/blocks/design';

export type EditHistory = Steps<ViewDefinition>;

export const EMPTY_DEFINITION: ViewDefinition = { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [] };

/** What a diagnostic's pointer names: the deepest node on its path, and the field past it. */
export function pointerTarget(
  definition: ViewDefinition,
  pointer: string,
): { readonly node: string | null; readonly field: string | null } {
  let best: Located | undefined;
  for (const entry of walk(definition)) {
    if (
      (pointer === entry.pointer || pointer.startsWith(`${entry.pointer}/`)) &&
      (best === undefined || entry.pointer.length > best.pointer.length)
    ) {
      best = entry;
    }
  }
  if (best === undefined) {
    return { node: null, field: null };
  }
  const rest = pointer.slice(best.pointer.length);
  return { node: best.node.id, field: rest === '' ? null : rest };
}

/** The ids with an error on them or below their own fields, for the canvas' badges. */
export function nodesOf(definition: ViewDefinition, pointers: readonly string[]): ReadonlySet<string> {
  const ids = new Set<string>();
  for (const pointer of pointers) {
    const { node } = pointerTarget(definition, pointer);
    if (node !== null) {
      ids.add(node);
    }
  }
  return ids;
}
