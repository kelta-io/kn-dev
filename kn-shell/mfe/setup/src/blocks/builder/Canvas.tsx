// The stage and its Outline (spec p2/35 R4, R25, R36). The stage is the runtime's own page, drawn
// by the shared core over the draft (`Preview`): the builder holds no renderer of its own. The
// Outline is the node tree by name, with its slots as drop zones. Each node subscribes to its own
// selection and diagnostics, and is memoized by identity, so a selection repaints two nodes
// however large the view is (R23).
import { Badge, cn, useT } from '@kn/ui';
import { type DragEvent, type KeyboardEvent, memo, type ReactNode, useCallback } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import { COMPONENT_DRAG, descriptorOf, dropComponent, dropNode, NODE_DRAG } from './edits.ts';
import {
  type BuilderNode,
  type ComponentNode,
  locate,
  moveNode,
  nodesOf,
  outPlace,
  type Place,
  removeNode,
  siblingPlace,
  walk,
} from './model.ts';
import { Preview } from './Preview.tsx';
import { fieldLabel, RECORD_CONTROL, RECORD_FIELD } from './recordPage.ts';
import { type BuilderStore, copyText, type Descriptor } from './store.ts';
import { UpgradeButton } from './Upgrade.tsx';

const isBinding = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && Object.keys(value).some((key) => key.startsWith('$'));

type CopyOf = (key: string) => string | undefined;

/**
 * A binding as the author sees it, since the canvas has no values. A `$message` shows its copy,
 * the author's unsaved edit included, with its placeholders as written; a missing key shows the
 * key, visibly, as the runtime does (spec p2/41 → Copy).
 */
function shown(value: unknown, copyOf: CopyOf): unknown {
  if (!isBinding(value)) {
    return value;
  }
  if (typeof value.$message === 'string') {
    return copyOf(value.$message) ?? value.$message;
  }
  const [kind] = Object.keys(value);
  return `{${kind}: ${String(value[kind ?? ''])}}`;
}

/** The copy the canvas shows; it repaints only when the catalog or an edit changes. */
function useCopyOf(): CopyOf {
  const messages = useBuilder((state) => state.messages);
  const copy = useBuilder((state) => state.copy);
  return useCallback((key: string) => copyText({ messages, copy }, key), [messages, copy]);
}

function Gap({ place }: { readonly place: Place }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const onDrop = (event: DragEvent<HTMLDivElement>) => {
    event.preventDefault();
    event.stopPropagation();
    const key = event.dataTransfer.getData(COMPONENT_DRAG);
    const id = event.dataTransfer.getData(NODE_DRAG);
    if (key !== '') {
      dropComponent(store, key, place, t);
    } else if (id !== '') {
      dropNode(store, id, place, t);
    }
  };
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: a pointer's drop target; the keyboard moves with buttons (R20).
    <div
      data-testid="builder-drop"
      className="min-h-1 rounded hover:bg-accent"
      onDragOver={(event) => event.preventDefault()}
      onDrop={onDrop}
    />
  );
}

function NodeList({
  nodes,
  parent,
  slot,
}: {
  readonly nodes: readonly BuilderNode[];
  readonly parent: string | null;
  readonly slot: string | null;
}): ReactNode {
  return (
    <>
      <Gap place={{ parent, slot, index: 0 }} />
      {nodes.map((node, index) => (
        <div key={node.id}>
          <CanvasNode node={node} />
          <Gap place={{ parent, slot, index: index + 1 }} />
        </div>
      ))}
    </>
  );
}

function Slots({ node, descriptor }: { readonly node: ComponentNode; readonly descriptor: Descriptor }) {
  return Object.fromEntries(
    descriptor.slots.map((slot) => [
      slot.name,
      <div key={slot.name} className="min-h-6 rounded border border-dashed border-border p-1">
        <NodeList nodes={node.slots[slot.name] ?? []} parent={node.id} slot={slot.name} />
      </div>,
    ]),
  );
}

/** A record field in the Outline: its page label, else the collection's label for it (R16). */
function FieldName({ field, label }: { readonly field: string; readonly label: unknown }): ReactNode {
  const schema = useBuilder((state) => state.schema);
  return <span>{typeof label === 'string' && label !== '' ? label : fieldLabel(schema, field)}</span>;
}

/** A node's own literal `label` or `title`, which names it in the Outline when it has one. */
function literalTitle(node: ComponentNode): string | null {
  const text = [node.props.label, node.props.title].find((value) => typeof value === 'string' && value !== '');
  return typeof text === 'string' ? text : null;
}

/** A node in the Outline: its name, a record field's label, and its slots. */
function OutlineBody({
  node,
  descriptor,
}: {
  readonly node: ComponentNode;
  readonly descriptor: Descriptor;
}): ReactNode {
  const slots = Slots({ node, descriptor });
  return (
    <div className="grid gap-1">
      <span className="text-xs text-muted-foreground">{descriptor.displayName}</span>
      {(node.type === RECORD_FIELD || node.type === RECORD_CONTROL) && typeof node.props.field === 'string' ? (
        <FieldName field={node.props.field} label={node.props.label} />
      ) : (
        <span>{literalTitle(node)}</span>
      )}
      {Object.values(slots)}
    </div>
  );
}

function keyMove(store: BuilderStore, id: string, key: string): boolean {
  const before = locate(store.definition, id);
  if (before === undefined) {
    return false;
  }
  let place: Place | null = null;
  if (key === 'ArrowUp') {
    place = siblingPlace(store.definition, id, -1);
  } else if (key === 'ArrowDown') {
    place = siblingPlace(store.definition, id, 1);
  } else if (key === 'ArrowLeft') {
    place = outPlace(store.definition, id);
  } else if (key === 'ArrowRight') {
    place = intoPlace(store, id);
  }
  if (place === null) {
    return false;
  }
  const target = place;
  store.edit((definition) => moveNode(definition, id, target), id);
  return true;
}

/** Into the first slot of the sibling before: where "Move in" goes. */
export function intoPlace(store: BuilderStore, id: string): Place | null {
  const found = locate(store.definition, id);
  if (found === undefined || found.index === 0) {
    return null;
  }
  const siblings = [...walk(store.definition)].filter(
    (item) => item.parent === found.parent && item.slot === found.slot,
  );
  const before = siblings[found.index - 1]?.node;
  if (before?.kind !== 'component') {
    return null;
  }
  const slot = descriptorOf(store, before.type)?.slots[0];
  return slot === undefined
    ? null
    : { parent: before.id, slot: slot.name, index: (before.slots[slot.name] ?? []).length };
}

const CanvasNode = memo(function CanvasNode({ node }: { readonly node: BuilderNode }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const selected = useBuilder((state) => state.selected === node.id);
  const invalid = useBuilder((state) =>
    nodesOf(
      state.history.present,
      state.diagnostics.filter((item) => item.severity === 'error').map((item) => item.pointer),
    ).has(node.id),
  );
  const descriptor = useBuilder((state) =>
    node.kind === 'component' ? state.catalog.find((entry) => entry.key === node.type) : undefined,
  );
  const onKeyDown = useCallback(
    (event: KeyboardEvent<HTMLDivElement>) => {
      if (event.target !== event.currentTarget) {
        return;
      }
      if (event.key === 'Enter' || event.key === ' ') {
        event.preventDefault();
        store.select(node.id);
      } else if (event.key === 'Escape') {
        store.select(null);
      } else if (event.key === 'Delete' || event.key === 'Backspace') {
        event.preventDefault();
        store.select(null);
        store.edit((definition) => removeNode(definition, node.id), t('core.builder.removed', { name: node.id }));
      } else if (event.altKey && keyMove(store, node.id, event.key)) {
        event.preventDefault();
      }
    },
    [store, node.id, t],
  );
  const copyOf = useCopyOf();
  const hidden = node.visible === false;
  const major = node.kind === 'component' ? node.componentVersion.split('.')[0] : undefined;
  const known = descriptor !== undefined && descriptor.version.split('.')[0] === major;
  return (
    // biome-ignore lint/a11y/useSemanticElements: a fieldset would bring a form's meaning to a page node.
    <div
      role="group"
      aria-label={node.kind === 'component' ? (descriptor?.displayName ?? node.type) : t('core.builder.text')}
      aria-current={selected ? 'true' : undefined}
      // biome-ignore lint/a11y/noNoninteractiveTabindex: a node is selected and moved from the keyboard (R20).
      tabIndex={0}
      draggable
      data-testid={`builder-node-${node.id}`}
      className={cn(
        'rounded border border-transparent p-1 [content-visibility:auto]',
        selected && 'border-primary',
        invalid && 'border-destructive',
        hidden && 'opacity-50',
      )}
      onClick={(event) => {
        event.stopPropagation();
        store.select(node.id);
      }}
      onKeyDown={onKeyDown}
      onDragStart={(event) => {
        event.stopPropagation();
        event.dataTransfer.setData(NODE_DRAG, node.id);
      }}
    >
      {invalid ? <Badge tone="danger">{t('core.builder.hasError')}</Badge> : null}
      {node.kind === 'text' ? (
        <span>{String(shown(node.value, copyOf))}</span>
      ) : known ? (
        <OutlineBody node={node} descriptor={descriptor} />
      ) : (
        <div data-testid={`builder-unknown-${node.id}`} className="grid gap-1">
          <span>{t('core.builder.unknown', { type: node.type, version: node.componentVersion })}</span>
          <UpgradeButton node={node} />
        </div>
      )}
    </div>
  );
});

/** The node tree by name, the author's other way to select and drop (R4). */
export function Outline(): ReactNode {
  const t = useT();
  const nodes = useBuilder((state) => state.history.present.nodes);
  return (
    <section data-testid="builder-outline" className="layout-outline" aria-label={t('core.flows.outlineToggle')}>
      <NodeList nodes={nodes} parent={null} slot={null} />
    </section>
  );
}

export function Canvas(): ReactNode {
  const previewing = useBuilder((state) => state.previewing);
  return (
    <>
      <Preview designing={!previewing} />
      {!previewing && <Outline />}
    </>
  );
}
