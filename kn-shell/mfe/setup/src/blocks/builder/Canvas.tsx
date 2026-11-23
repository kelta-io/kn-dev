// The canvas (spec p2/35 R4): the tree in the runtime's layout. Layout blocks render as the runtime
// does, with their slots as drop zones; a data or setup block shows its name, so editing runs no
// read. Each node subscribes to its own selection and diagnostics, and is memoized by identity, so
// a selection repaints two nodes however large the view is (R23).
import { createViewRegistry, type ViewComponentProps, type ViewRegistryEntry } from '@kn/blocks/view-runtime';
import { Badge, cn, useT } from '@kn/ui';
import { Component, type DragEvent, type KeyboardEvent, memo, type ReactNode, useCallback } from 'react';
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

const REGISTRY = createViewRegistry();

/** A form block's controls: the canvas never submits. */
const NO_FORM = {} as ViewComponentProps['form'];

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

/** Whether a node renders as the runtime does: layout only, no table part, no read. */
function live(entry: ViewRegistryEntry | undefined, descriptor: Descriptor | undefined): entry is ViewRegistryEntry {
  return (
    entry !== undefined &&
    descriptor !== undefined &&
    descriptor.category !== 'data' &&
    entry.bundle === null &&
    entry.role === undefined &&
    entry.children === undefined
  );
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

/** A block whose preview throws still stands on the canvas, by name. */
class Boundary extends Component<{ readonly fallback: ReactNode; readonly children: ReactNode }, { failed: boolean }> {
  override state = { failed: false };
  static getDerivedStateFromError(): { failed: boolean } {
    return { failed: true };
  }
  override render(): ReactNode {
    return this.state.failed ? this.props.fallback : this.props.children;
  }
}

/** A record field on the canvas: its page label, else the collection's label for it (R16). */
function FieldName({ field, label }: { readonly field: string; readonly label: unknown }): ReactNode {
  const schema = useBuilder((state) => state.schema);
  return <span>{typeof label === 'string' && label !== '' ? label : fieldLabel(schema, field)}</span>;
}

function NodeBody({ node, descriptor }: { readonly node: ComponentNode; readonly descriptor: Descriptor }): ReactNode {
  const entry = REGISTRY.get(node.type);
  const copyOf = useCopyOf();
  const slots = Slots({ node, descriptor });
  const named = (
    <div className="grid gap-1">
      <span className="text-xs text-muted-foreground">{descriptor.displayName}</span>
      {(node.type === RECORD_FIELD || node.type === RECORD_CONTROL) && typeof node.props.field === 'string' ? (
        <FieldName field={node.props.field} label={node.props.label} />
      ) : null}
      {Object.values(slots)}
    </div>
  );
  if (!live(entry, descriptor)) {
    return named;
  }
  const props = Object.fromEntries(Object.entries(node.props).map(([name, value]) => [name, shown(value, copyOf)]));
  return (
    <Boundary fallback={named}>
      <entry.Component
        testId={`builder-preview-${node.id}`}
        nodeId={node.id}
        storageKey={`builder:${node.id}`}
        props={props}
        slots={slots}
        on={{}}
        pending
        form={NO_FORM}
      />
    </Boundary>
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
        <NodeBody node={node} descriptor={descriptor} />
      ) : (
        <div data-testid={`builder-unknown-${node.id}`} className="grid gap-1">
          <span>{t('core.builder.unknown', { type: node.type, version: node.componentVersion })}</span>
          <UpgradeButton node={node} />
        </div>
      )}
    </div>
  );
});

export function Canvas(): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const nodes = useBuilder((state) => state.history.present.nodes);
  const previewing = useBuilder((state) => state.previewing);
  const recordPage = useBuilder((state) => state.recordKind?.slot === 'detail.page');
  if (recordPage) {
    return (
      <>
        <Preview designing={!previewing} />
        {!previewing && (
          <section data-testid="builder-outline" className="layout-outline" aria-label={t('core.flows.outlineToggle')}>
            <NodeList nodes={nodes} parent={null} slot={null} />
          </section>
        )}
      </>
    );
  }
  if (previewing) {
    return <Preview />;
  }
  return (
    // Clicking the page's background deselects; Escape on a node does the same from the keyboard.
    // biome-ignore lint/a11y/useKeyWithClickEvents: see above.
    <section
      data-testid="builder-canvas"
      aria-label={t('core.builder.canvas')}
      className="min-h-64 rounded border border-border p-2"
      onClick={() => store.select(null)}
    >
      <NodeList nodes={nodes} parent={null} slot={null} />
    </section>
  );
}
