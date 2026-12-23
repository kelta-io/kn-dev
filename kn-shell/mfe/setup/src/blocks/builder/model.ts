// The view builder's model (spec p2/35): pure edits of a `ui-views` definition. Nothing here reads
// the catalog or validates: the server's validator is the only one (R9). Every edit answers a new
// definition; the input is never changed, so undo can keep old ones.
import type { ViewDefinition, ViewDefinitionComponentNode, ViewDefinitionNode } from '@kn/sdk';

export type BuilderNode = ViewDefinitionNode;
export type ComponentNode = ViewDefinitionComponentNode;

/** A place in the tree: a slot of a node, or the root list (`parent: null`). */
export interface Place {
  readonly parent: string | null;
  readonly slot: string | null;
  readonly index: number;
}

export interface Located extends Place {
  readonly node: BuilderNode;
  /** The node's JSON pointer, rooted at the definition. */
  readonly pointer: string;
}

export const EMPTY_DEFINITION: ViewDefinition = { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [] };

const isComponent = (node: BuilderNode): node is ComponentNode => node.kind === 'component';

/** Every node with its place, parents before children, in document order. */
export function* walk(definition: ViewDefinition): Generator<Located> {
  function* inner(
    nodes: readonly BuilderNode[],
    parent: string | null,
    slot: string | null,
    base: string,
  ): Generator<Located> {
    for (const [index, node] of nodes.entries()) {
      const pointer = `${base}/${index}`;
      yield { node, parent, slot, index, pointer };
      if (isComponent(node)) {
        for (const [name, children] of Object.entries(node.slots)) {
          yield* inner(children, node.id, name, `${pointer}/slots/${name}`);
        }
      }
    }
  }
  yield* inner(definition.nodes, null, null, '/nodes');
}

export function locate(definition: ViewDefinition, id: string): Located | undefined {
  for (const entry of walk(definition)) {
    if (entry.node.id === id) {
      return entry;
    }
  }
  return undefined;
}

/** Replaces the list at a place's parent and slot; every other list is shared with the input. */
function withList(
  definition: ViewDefinition,
  parent: string | null,
  slot: string | null,
  change: (nodes: readonly BuilderNode[]) => readonly BuilderNode[],
): ViewDefinition {
  if (parent === null) {
    return { ...definition, nodes: [...change(definition.nodes)] };
  }
  return updateNode(definition, parent, (node) => {
    if (!isComponent(node) || slot === null) {
      return node;
    }
    const next = change(node.slots[slot] ?? []);
    const { [slot]: _old, ...slots } = node.slots;
    return { ...node, slots: next.length === 0 ? slots : { ...slots, [slot]: [...next] } };
  });
}

/** Unchanged nodes keep their identity, so a memoized canvas node repaints only when it changed. */
function mapNodes(
  nodes: readonly BuilderNode[],
  id: string,
  change: (node: BuilderNode) => BuilderNode,
): readonly BuilderNode[] {
  let changed = false;
  const next = nodes.map((node) => {
    let result = node;
    if (node.id === id) {
      result = change(node);
    } else if (isComponent(node)) {
      let slotChanged = false;
      const slots = Object.fromEntries(
        Object.entries(node.slots).map(([name, children]) => {
          const mapped = mapNodes(children, id, change);
          slotChanged ||= mapped !== children;
          return [name, mapped];
        }),
      );
      if (slotChanged) {
        result = { ...node, slots } as ComponentNode;
      }
    }
    changed ||= result !== node;
    return result;
  });
  return changed ? next : nodes;
}

export function updateNode(
  definition: ViewDefinition,
  id: string,
  change: (node: BuilderNode) => BuilderNode,
): ViewDefinition {
  return { ...definition, nodes: [...mapNodes(definition.nodes, id, change)] };
}

export function insertNode(definition: ViewDefinition, place: Place, node: BuilderNode): ViewDefinition {
  return withList(definition, place.parent, place.slot, (nodes) => [
    ...nodes.slice(0, place.index),
    node,
    ...nodes.slice(place.index),
  ]);
}

export function removeNode(definition: ViewDefinition, id: string): ViewDefinition {
  const found = locate(definition, id);
  return found === undefined
    ? definition
    : withList(definition, found.parent, found.slot, (nodes) => nodes.filter((node) => node.id !== id));
}

/** Whether `id` is `ancestor` or stands under it: a node never moves into its own subtree (R4). */
export function isWithin(definition: ViewDefinition, id: string, ancestor: string): boolean {
  for (let at: string | null = id; at !== null; at = locate(definition, at)?.parent ?? null) {
    if (at === ancestor) {
      return true;
    }
  }
  return false;
}

/** Moves a node, or answers the definition unchanged when the place is inside the node itself. */
export function moveNode(definition: ViewDefinition, id: string, place: Place): ViewDefinition {
  const found = locate(definition, id);
  if (found === undefined || (place.parent !== null && isWithin(definition, place.parent, id))) {
    return definition;
  }
  const sameList = found.parent === place.parent && found.slot === place.slot;
  const index = sameList && found.index < place.index ? place.index - 1 : place.index;
  return insertNode(removeNode(definition, id), { ...place, index }, found.node);
}

/** The place one step before or after, in the same list; null at an end. */
export function siblingPlace(definition: ViewDefinition, id: string, step: -1 | 1): Place | null {
  const found = locate(definition, id);
  if (found === undefined) {
    return null;
  }
  const size = listOf(definition, found.parent, found.slot).length;
  const target = found.index + step;
  if (target < 0 || target >= size) {
    return null;
  }
  return { parent: found.parent, slot: found.slot, index: step === 1 ? target + 1 : target };
}

function listOf(definition: ViewDefinition, parent: string | null, slot: string | null): readonly BuilderNode[] {
  if (parent === null) {
    return definition.nodes;
  }
  const node = locate(definition, parent)?.node;
  return node !== undefined && isComponent(node) && slot !== null ? (node.slots[slot] ?? []) : [];
}

/** Right after the node's parent; null at the root. */
export function outPlace(definition: ViewDefinition, id: string): Place | null {
  const found = locate(definition, id);
  const parent = found?.parent === null || found === undefined ? undefined : locate(definition, found.parent);
  return parent === undefined ? null : { parent: parent.parent, slot: parent.slot, index: parent.index + 1 };
}

/** A new id from the component's last key segment, unique in the view, text nodes included. */
export function newNodeId(definition: ViewDefinition, key: string): string {
  const taken = new Set([...walk(definition)].map(({ node }) => node.id));
  const base = (key.split('.').at(-1) ?? 'node').replace(/[^A-Za-z0-9]/g, '').slice(0, 56) || 'node';
  for (let suffix = 1; ; suffix += 1) {
    const id = suffix === 1 ? base : `${base}${suffix}`;
    if (!taken.has(id)) {
      return id;
    }
  }
}

export function newComponent(definition: ViewDefinition, key: string, version: string): ComponentNode {
  return {
    kind: 'component',
    id: newNodeId(definition, key),
    type: key,
    componentVersion: version,
    props: {},
    slots: {},
    events: {},
  };
}

/**
 * A copy of the node and everything under it, with new ids unique in the view, right after the
 * original (R30). Answers the definition and the copy's id; the input is never changed.
 */
export function duplicateNode(
  definition: ViewDefinition,
  id: string,
): { readonly definition: ViewDefinition; readonly id: string } | undefined {
  const found = locate(definition, id);
  if (found === undefined) {
    return undefined;
  }
  const taken = new Set([...walk(definition)].map(({ node }) => node.id));
  const fresh = (old: string): string => {
    const base = old.replace(/\d+$/, '') || 'node';
    for (let suffix = 2; ; suffix += 1) {
      const next = `${base}${suffix}`;
      if (!taken.has(next)) {
        taken.add(next);
        return next;
      }
    }
  };
  const copy = (node: BuilderNode): BuilderNode =>
    isComponent(node)
      ? {
          ...node,
          id: fresh(node.id),
          slots: Object.fromEntries(Object.entries(node.slots).map(([name, children]) => [name, children.map(copy)])),
        }
      : { ...node, id: fresh(node.id) };
  const twin = copy(found.node);
  return {
    definition: insertNode(definition, { parent: found.parent, slot: found.slot, index: found.index + 1 }, twin),
    id: twin.id,
  };
}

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

/** Undo depth and the window that merges edits into one step (R11). */
export const UNDO_DEPTH = 50;
export const COALESCE_MS = 400;

export interface EditHistory {
  readonly present: ViewDefinition;
  readonly past: readonly ViewDefinition[];
  readonly future: readonly ViewDefinition[];
  /** When the newest step was made, for the coalescing window. */
  readonly at: number;
}

export const startHistory = (present: ViewDefinition): EditHistory => ({
  present,
  past: [],
  future: [],
  at: Number.NEGATIVE_INFINITY,
});

/**
 * Records an edit. Within the window it replaces the newest step, so a word typed is one undo. A
 * `whole` edit (a block added, moved, copied or removed) is always a step of its own: it joins no
 * edit before it, and none after joins it.
 */
export function commit(history: EditHistory, next: ViewDefinition, now: number, whole = false): EditHistory {
  if (next === history.present) {
    return history;
  }
  if (!whole && now - history.at < COALESCE_MS) {
    return { ...history, present: next, future: [], at: now };
  }
  return {
    present: next,
    past: [...history.past, history.present].slice(-UNDO_DEPTH),
    future: [],
    at: whole ? Number.NEGATIVE_INFINITY : now,
  };
}

export function undo(history: EditHistory): EditHistory {
  const previous = history.past.at(-1);
  return previous === undefined
    ? history
    : {
        present: previous,
        past: history.past.slice(0, -1),
        future: [history.present, ...history.future],
        at: Number.NEGATIVE_INFINITY,
      };
}

export function redo(history: EditHistory): EditHistory {
  const [next, ...future] = history.future;
  return next === undefined
    ? history
    : { present: next, past: [...history.past, history.present], future, at: Number.NEGATIVE_INFINITY };
}
