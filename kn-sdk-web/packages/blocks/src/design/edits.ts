// The stage's edits that read the catalog: where a new node goes, and what a slot can hold (kn-dev specs
// p2/35 R4, p11/04 R24).
import type { StageComponent, StageHost } from './host.ts';
import { type ComponentNode, insertNode, isWithin, locate, moveNode, newComponent, type Place, walk } from './tree.ts';

export const COMPONENT_DRAG = 'application/x-kn-component';
export const NODE_DRAG = 'application/x-kn-node';

/**
 * What is being dragged, for the stage's drop indicator: a browser hides a drag's data until the
 * drop, so the drag's start says what it carries (p2/35 R31).
 */
export const dragging: { key: string | null; node: string | null } = { key: null, node: null };

export const startDrag = (what: { key?: string; node?: string }): void => {
  dragging.key = what.key ?? null;
  dragging.node = what.node ?? null;
};

export const endDrag = (): void => startDrag({});

type Reads = Pick<StageHost, 'definition' | 'component'>;

/** Whether the drag in progress would be refused at `where` (p2/35 R31): a full or non-accepting slot, or a cycle. */
export function dragRefused(host: Reads, where: Place): boolean {
  if (dragging.node !== null) {
    const moving = locate(host.definition, dragging.node)?.node;
    return (
      (where.parent !== null && isWithin(host.definition, where.parent, dragging.node)) ||
      !slotHasRoom(host, where, dragging.node) ||
      (moving?.kind === 'component' && !takes(host, where, moving.type))
    );
  }
  return dragging.key !== null && (!slotHasRoom(host, where) || !takes(host, where, dragging.key));
}

/** Whether `place` can take one more node: a `multiple: false` slot holds one (p2/35 R4). */
export function slotHasRoom(host: Reads, place: Place, moving?: string): boolean {
  if (place.parent === null || place.slot === null) {
    return true;
  }
  const parent = locate(host.definition, place.parent)?.node;
  if (parent?.kind !== 'component') {
    return false;
  }
  const slot = host.component(parent.type)?.slots.find((item) => item.name === place.slot);
  if (slot === undefined) {
    return false;
  }
  const held = (parent.slots[place.slot] ?? []).filter((node) => node.id !== moving);
  return slot.multiple || held.length === 0;
}

/** The keys a place takes (kn-dev spec p2/44 R3): its slot's `accepts`, or null for any key. */
export function slotAccepts(host: Reads, place: Place): readonly string[] | null {
  if (place.parent === null || place.slot === null) {
    return null;
  }
  const parent = locate(host.definition, place.parent)?.node;
  if (parent?.kind !== 'component') {
    return null;
  }
  return host.component(parent.type)?.slots.find((item) => item.name === place.slot)?.accepts ?? null;
}

const takes = (host: Reads, place: Place, key: string): boolean => slotAccepts(host, place)?.includes(key) ?? true;

/**
 * The place a click adds to: the selection's first slot with room (that takes `key`, when one is
 * given), else the end of the root.
 */
export function clickPlace(host: Reads & Pick<StageHost, 'selected'>, key?: string): Place {
  const { selected } = host;
  const node = selected === null ? undefined : locate(host.definition, selected)?.node;
  if (node?.kind === 'component') {
    for (const slot of host.component(node.type)?.slots ?? []) {
      const place = { parent: node.id, slot: slot.name, index: (node.slots[slot.name] ?? []).length };
      if (slotHasRoom(host, place) && (key === undefined || takes(host, place, key))) {
        return place;
      }
    }
  }
  return { parent: null, slot: null, index: host.definition.nodes.length };
}

/** Puts a new node at `where`, with what `fill` gives it. */
export function placeComponent(
  host: StageHost,
  entry: StageComponent,
  where: Place,
  fill: (node: ComponentNode) => ComponentNode = (node) => node,
): void {
  if (!slotHasRoom(host, where)) {
    host.refuse(host.text('slotFull'));
    return;
  }
  if (!takes(host, where, entry.key)) {
    host.refuse(host.text('slotRefuses', { name: entry.displayName }));
    return;
  }
  const made = host.make?.(entry.key);
  if (made === null) return;
  const node = fill(made ?? newComponent(host.definition, entry.key, entry.version));
  host.edit((tree) => insertNode(tree, where, node), host.text('added', { name: entry.displayName }));
  host.select(node.id);
}

export function dropComponent(host: StageHost, key: string, where: Place): void {
  const entry = host.component(key);
  if (entry !== undefined) {
    placeComponent(host, entry, where);
  }
}

export function dropNode(host: StageHost, id: string, where: Place): void {
  if (where.parent !== null && isWithin(host.definition, where.parent, id)) {
    host.refuse(host.text('moveCycle'));
    return;
  }
  if (!slotHasRoom(host, where, id)) {
    host.refuse(host.text('slotFull'));
    return;
  }
  const moving = locate(host.definition, id)?.node;
  if (moving?.kind === 'component' && !takes(host, where, moving.type)) {
    host.refuse(host.text('slotRefuses', { name: moving.type }));
    return;
  }
  host.edit((tree) => moveNode(tree, id, where), host.text('moved', { name: id }));
}

/** Into the first slot of the sibling before: where "Move in" goes. */
export function intoPlace(host: Reads, id: string): Place | null {
  const found = locate(host.definition, id);
  if (found === undefined || found.index === 0) {
    return null;
  }
  const siblings = [...walk(host.definition)].filter(
    (item) => item.parent === found.parent && item.slot === found.slot,
  );
  const before = siblings[found.index - 1]?.node;
  if (before?.kind !== 'component') {
    return null;
  }
  const slot = host.component(before.type)?.slots[0];
  return slot === undefined
    ? null
    : { parent: before.id, slot: slot.name, index: (before.slots[slot.name] ?? []).length };
}
