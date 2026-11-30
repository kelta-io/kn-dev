// The builder's edits that read the catalog: where a new node goes, and what a slot can hold.
import { type Translate, toast } from '@kn/ui';
import { type ComponentNode, insertNode, isWithin, locate, moveNode, newComponent, type Place, walk } from './model.ts';
import { PAGE_KINDS, RECORD_SECTION } from './recordPage.ts';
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

/** The keys a place takes (kn-dev spec p2/44 R3): its slot's `accepts`, or null for any key. */
export function slotAccepts(store: BuilderStore, place: Place): readonly string[] | null {
  if (place.parent === null || place.slot === null) {
    return null;
  }
  const parent = locate(store.definition, place.parent)?.node;
  if (parent?.kind !== 'component') {
    return null;
  }
  return descriptorOf(store, parent.type)?.slots.find((item) => item.name === place.slot)?.accepts ?? null;
}

const takes = (store: BuilderStore, place: Place, key: string): boolean =>
  slotAccepts(store, place)?.includes(key) ?? true;

/**
 * The place a click adds to: the selection's first slot with room (that takes `key`, when one is
 * given), else the end of the root.
 */
export function clickPlace(store: BuilderStore, key?: string): Place {
  const { selected } = store.get();
  const node = selected === null ? undefined : locate(store.definition, selected)?.node;
  if (node?.kind === 'component') {
    for (const slot of descriptorOf(store, node.type)?.slots ?? []) {
      const place = { parent: node.id, slot: slot.name, index: (node.slots[slot.name] ?? []).length };
      if (slotHasRoom(store, place) && (key === undefined || takes(store, place, key))) {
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
  if (!takes(store, where, entry.key)) {
    toast(t('core.builder.slotRefuses', { name: entry.displayName }), 'danger');
    return;
  }
  const node: ComponentNode = newComponent(store.definition, entry.key, entry.version);
  store.edit((definition) => insertNode(definition, where, node), t('core.builder.added', { name: entry.displayName }));
  store.select(node.id);
}

export function addComponent(store: BuilderStore, entry: Descriptor, t: Translate): void {
  place(store, entry, clickPlace(store, entry.key), t);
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
  const moving = locate(store.definition, id)?.node;
  if (moving?.kind === 'component' && !takes(store, where, moving.type)) {
    toast(t('core.builder.slotRefuses', { name: moving.type }), 'danger');
    return;
  }
  store.edit((definition) => moveNode(definition, id, where), t('core.builder.moved', { name: id }));
}

/**
 * Where a palette field goes (R16): into the selection when it has a slot, else the end of the
 * first record section, else the end of the record page's body or the form's sections.
 */
function fieldPlace(store: BuilderStore): Place {
  const { selected } = store.get();
  const node = selected === null ? undefined : locate(store.definition, selected)?.node;
  if (node?.kind === 'component' && (descriptorOf(store, node.type)?.slots.length ?? 0) > 0) {
    return clickPlace(store);
  }
  const components = [...walk(store.definition)]
    .map((entry) => entry.node)
    .filter((item): item is ComponentNode => item.kind === 'component');
  const section = components.find((item) => item.type === RECORD_SECTION);
  if (section !== undefined) {
    return { parent: section.id, slot: 'children', index: (section.slots.children ?? []).length };
  }
  const kind = store.get().recordKind ?? PAGE_KINDS['detail.page'];
  const root = components.find((item) => item.type === kind.block);
  if (root !== undefined) {
    return { parent: root.id, slot: kind.body, index: (root.slots[kind.body] ?? []).length };
  }
  return clickPlace(store);
}

/** Adds the record view's field `field`: a `kn.record-field` on a page, a `kn.record-control` on a form (R16). */
export function addField(store: BuilderStore, field: string, label: string, t: Translate): void {
  const entry = descriptorOf(store, (store.get().recordKind ?? PAGE_KINDS['detail.page']).field);
  if (entry === undefined) {
    return;
  }
  const where = fieldPlace(store);
  if (!slotHasRoom(store, where)) {
    toast(t('core.builder.slotFull'), 'danger');
    return;
  }
  const node: ComponentNode = { ...newComponent(store.definition, entry.key, entry.version), props: { field } };
  store.edit((definition) => insertNode(definition, where, node), t('core.builder.added', { name: label }));
  store.select(node.id);
}
