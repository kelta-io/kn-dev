// The builder's edits that read the catalog: where a new node goes, and what a slot can hold.
import { type Translate, toast } from '@kn/ui';
import { type ComponentNode, insertNode, isWithin, locate, moveNode, newComponent, type Place } from './model.ts';
import type { BuilderStore, Descriptor } from './store.ts';

export const COMPONENT_DRAG = 'application/x-kn-component';
export const NODE_DRAG = 'application/x-kn-node';

export function descriptorOf(store: BuilderStore, key: string): Descriptor | undefined {
  return store.get().catalog.find((entry) => entry.key === key);
}

/** Whether `place` can take one more node: a `multiple: false` slot holds one (R4). */
export function slotHasRoom(store: BuilderStore, place: Place, moving?: string): boolean {
  if (place.parent === null || place.slot === null) {
    return true;
  }
  const parent = locate(store.definition, place.parent)?.node;
  if (parent?.kind !== 'component') {
    return false;
  }
  const slot = descriptorOf(store, parent.type)?.slots.find((item) => item.name === place.slot);
  if (slot === undefined) {
    return false;
  }
  const held = (parent.slots[place.slot] ?? []).filter((node) => node.id !== moving);
  return slot.multiple || held.length === 0;
}

/** The place a click adds to: the selection's first slot with room, else the end of the root. */
function clickPlace(store: BuilderStore): Place {
  const { selected } = store.get();
  const node = selected === null ? undefined : locate(store.definition, selected)?.node;
  if (node?.kind === 'component') {
    for (const slot of descriptorOf(store, node.type)?.slots ?? []) {
      const place = { parent: node.id, slot: slot.name, index: (node.slots[slot.name] ?? []).length };
      if (slotHasRoom(store, place)) {
        return place;
      }
    }
  }
  return { parent: null, slot: null, index: store.definition.nodes.length };
}

function place(store: BuilderStore, entry: Descriptor, where: Place, t: Translate): void {
  if (!slotHasRoom(store, where)) {
    toast(t('core.builder.slotFull'), 'danger');
    return;
  }
  const node: ComponentNode = newComponent(store.definition, entry.key, entry.version);
  store.edit((definition) => insertNode(definition, where, node), t('core.builder.added', { name: entry.displayName }));
  store.select(node.id);
}

export function addComponent(store: BuilderStore, entry: Descriptor, t: Translate): void {
  place(store, entry, clickPlace(store), t);
}

export function dropComponent(store: BuilderStore, key: string, where: Place, t: Translate): void {
  const entry = descriptorOf(store, key);
  if (entry !== undefined) {
    place(store, entry, where, t);
  }
}

export function dropNode(store: BuilderStore, id: string, where: Place, t: Translate): void {
  if (where.parent !== null && isWithin(store.definition, where.parent, id)) {
    toast(t('core.builder.moveCycle'), 'danger');
    return;
  }
  if (!slotHasRoom(store, where, id)) {
    toast(t('core.builder.slotFull'), 'danger');
    return;
  }
  store.edit((definition) => moveNode(definition, id, where), t('core.builder.moved', { name: id }));
}
