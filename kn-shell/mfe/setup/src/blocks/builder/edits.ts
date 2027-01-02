// The builder's edits that read the catalog: where a new node goes, and what a slot can hold. The rules
// are the stage's (`@kn/blocks/design`, kn-dev spec p11/04 R24); this file gives them the builder's store.
import {
  intoPlace as intoPlaceOf,
  placeComponent,
  type StageHost,
  type StageText,
  clickPlace as stageClickPlace,
  slotAccepts as stageSlotAccepts,
  slotHasRoom as stageSlotHasRoom,
} from '@kn/blocks/design';
import { type Translate, toast } from '@kn/ui';
import { type BuilderNode, type ComponentNode, insertNode, locate, newComponent, type Place, walk } from './model.ts';
import { fieldLabel, PAGE_KINDS, RECORD_CONTROL, RECORD_FIELD, RECORD_SECTION } from './recordPage.ts';
import type { BuilderStore, Descriptor } from './store.ts';

export { COMPONENT_DRAG, endDrag, startDrag } from '@kn/blocks/design';

const TEXT: Readonly<Record<StageText, string>> = {
  actions: 'core.builder.rowActions',
  added: 'core.builder.added',
  delete: 'core.builder.delete',
  down: 'core.builder.down',
  drag: 'core.builder.drag',
  duplicate: 'core.builder.duplicate',
  duplicated: 'core.builder.duplicated',
  in: 'core.builder.in',
  inlineEdit: 'core.builder.inlineEdit',
  moveCycle: 'core.builder.moveCycle',
  moved: 'core.builder.moved',
  out: 'core.builder.out',
  removed: 'core.builder.removed',
  slotFull: 'core.builder.slotFull',
  slotRefuses: 'core.builder.slotRefuses',
  stageDelete: 'core.builder.stageDelete',
  stageDown: 'core.builder.stageDown',
  stageDrag: 'core.builder.stageDrag',
  stageDuplicate: 'core.builder.stageDuplicate',
  stageIn: 'core.builder.stageIn',
  stageOut: 'core.builder.stageOut',
  stageToolbar: 'core.builder.stageToolbar',
  stageUp: 'core.builder.stageUp',
  text: 'core.builder.text',
  up: 'core.builder.up',
};

/** What the stage reads and edits of this builder. */
export function stageHost(store: BuilderStore, t: Translate): StageHost {
  return {
    get definition() {
      return store.definition;
    },
    get selected() {
      return store.get().selected;
    },
    subscribe: store.subscribe,
    component: (key) => descriptorOf(store, key),
    nameOf: (node) => nameOf(store, node, t),
    select: (id) => store.select(id),
    edit: (change, announcement) => store.edit(change, announcement),
    text: (key, params) => t(TEXT[key], params),
    refuse: (message) => toast(message, 'danger'),
    copyText: (key) => store.copyText(key),
    setCopy: (key, text) => store.setCopy(key, text),
    focusProp: (id, prop) => document.getElementById(`builder-prop-${id}-${prop}`)?.focus(),
  };
}

/** Whether the catalog has this node's component in its major version. */
export const isKnown = (store: BuilderStore, node: ComponentNode): boolean =>
  descriptorOf(store, node.type)?.version.split('.')[0] === node.componentVersion.split('.')[0];

/**
 * A value as the author sees it, since the outline has no data. A `$message` is its words, the
 * author's unsaved ones included; a key that has none shows itself, as the runtime does (spec p2/41 →
 * Copy). Any other binding is named by its kind.
 */
function words(store: BuilderStore, value: unknown): string | undefined {
  if (typeof value !== 'object' || value === null) {
    return value === undefined || value === null || value === '' ? undefined : String(value);
  }
  const binding = Object.entries(value).find(([key]) => key.startsWith('$'));
  if (binding === undefined) {
    return undefined;
  }
  const [kind, name] = binding;
  return kind === '$message' ? (store.copyText(String(name)) ?? String(name)) : `{${kind}: ${String(name)}}`;
}

/** What a node is called in the outline: a text's words, a record field's label, a title. */
function nameOf(store: BuilderStore, node: BuilderNode, t: Translate): string | undefined {
  if (node.kind === 'text') {
    return words(store, node.value);
  }
  if (!isKnown(store, node)) {
    return t('core.builder.unknown', { type: node.type, version: node.componentVersion });
  }
  const { label, title, field } = node.props;
  const own = words(store, label) ?? words(store, title);
  return own === undefined && (node.type === RECORD_FIELD || node.type === RECORD_CONTROL) && typeof field === 'string'
    ? fieldLabel(store.get().schema, field)
    : own;
}

const reads = (store: BuilderStore) => ({
  definition: store.definition,
  selected: store.get().selected,
  component: (key: string) => descriptorOf(store, key),
});

export function descriptorOf(store: BuilderStore, key: string): Descriptor | undefined {
  return store.get().catalog.find((entry) => entry.key === key);
}

const slotHasRoom = (store: BuilderStore, place: Place): boolean => stageSlotHasRoom(reads(store), place);

/** The keys a place takes (kn-dev spec p2/44 R3): its slot's `accepts`, or null for any key. */
export const slotAccepts = (store: BuilderStore, place: Place): readonly string[] | null =>
  stageSlotAccepts(reads(store), place);

export const clickPlace = (store: BuilderStore, key?: string): Place => stageClickPlace(reads(store), key);

export function addComponent(store: BuilderStore, entry: Descriptor, t: Translate): void {
  placeComponent(stageHost(store, t), entry, clickPlace(store, entry.key));
}

/** Into the first slot of the sibling before: where "Move in" goes. */
export const intoPlace = (store: BuilderStore, id: string): Place | null => intoPlaceOf(reads(store), id);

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
