/**
 * The page's nodes as a list (kn-dev specs p11/04 R22, R35, p8/45 R14): what the stage does with a
 * pointer, this does with keys too. Alt and an arrow move a node, Delete removes it, and the focus goes
 * on from the row beside it. A selection repaints the two rows it changes, however long the page is.
 */
import { Button, cn, Icon, Menu, type MenuItem } from '@kn/ui';
import {
  type ComponentType,
  type DragEvent,
  type KeyboardEvent,
  memo,
  type ReactNode,
  useRef,
  useState,
  useSyncExternalStore,
} from 'react';
import { COMPONENT_DRAG, dropComponent, dropNode, endDrag, intoPlace, NODE_DRAG, startDrag } from './edits.ts';
import type { StageHost } from './host.ts';
import { type BuilderNode, duplicateNode, moveNode, outPlace, type Place, removeNode, siblingPlace } from './tree.ts';

/** What one builder adds to a row. They are components, so each follows the facts it needs and no row does. */
export interface OutlineExtras {
  /** In the row, after the name: a problem, a page break. */
  readonly Mark?: ComponentType<{ readonly node: BuilderNode }>;
  /** After the row: a control of its own. */
  readonly Beside?: ComponentType<{ readonly node: BuilderNode }>;
  /** More to do with a row, in its menu. */
  actions?(node: BuilderNode, place: Place): readonly MenuItem[];
}

export interface OutlineTestIds {
  readonly list: string;
  readonly row: (id: string) => string;
  readonly menu: string;
}

export interface OutlineProps {
  readonly host: StageHost;
  readonly label: string;
  /** What an empty page says. */
  readonly empty: string;
  readonly testIds: OutlineTestIds;
  /** Kept the same between draws, as `host` and `testIds` are: every row reads them. */
  readonly extras?: OutlineExtras;
  /** Where the keys go on when the last row goes; the outline itself, when not said. */
  readonly afterLast?: () => HTMLElement | null | undefined;
  readonly className?: string;
}

type Shared = Pick<OutlineProps, 'host' | 'testIds' | 'extras' | 'afterLast'>;

const LIST = '[data-kn-outline]';
const ROW = '[data-kn-outline-row]';

export function Outline({ label, empty, className, ...shared }: OutlineProps): ReactNode {
  const { host, testIds } = shared;
  const nodes = useSyncExternalStore(host.subscribe, () => host.definition.nodes);
  return (
    <section
      aria-label={label}
      tabIndex={-1}
      data-kn-outline
      data-testid={testIds.list}
      className={cn('flex min-w-0 flex-col gap-2', className)}
    >
      <h2 className="m-0 font-medium text-sm">{label}</h2>
      {nodes.length === 0 ? <p className="m-0 text-muted-fg text-sm">{empty}</p> : null}
      <Level {...shared} nodes={nodes} parent={null} slot={null} />
    </section>
  );
}

interface LevelProps extends Shared {
  readonly nodes: readonly BuilderNode[];
  readonly parent: string | null;
  readonly slot: string | null;
}

/** The nodes of one slot, and the end of it, where a drag may put one more. */
function Level({ nodes, parent, slot, ...shared }: LevelProps): ReactNode {
  return (
    <div className={cn(parent !== null && 'ms-3 border-border border-s ps-2')}>
      {nodes.length === 0 ? null : (
        <ul className="m-0 flex list-none flex-col gap-0.5 p-0">
          {nodes.map((node, index) => (
            <Item key={node.id} {...shared} node={node} parent={parent} slot={slot} index={index} />
          ))}
        </ul>
      )}
      <End host={shared.host} place={{ parent, slot, index: nodes.length }} />
    </div>
  );
}

/** A node's slots: the ones its component has, and any other it holds something in. */
function slotsOf(host: StageHost, node: BuilderNode): readonly (readonly [string, readonly BuilderNode[]])[] {
  if (node.kind !== 'component') return [];
  const own = host.component(node.type)?.slots.map(({ name }) => name) ?? [];
  const more = Object.entries(node.slots)
    .filter(([name, inner]) => inner.length > 0 && !own.includes(name))
    .map(([name]) => name);
  return [...own, ...more].map((name) => [name, node.slots[name] ?? []] as const);
}

interface ItemProps extends Shared {
  readonly node: BuilderNode;
  readonly parent: string | null;
  readonly slot: string | null;
  readonly index: number;
}

/** A node keeps its identity until it or something in it changes, so an edit draws its own branch alone. */
const Item = memo(function Item({ node, parent, slot, index, ...shared }: ItemProps): ReactNode {
  return (
    <li>
      <Row {...shared} node={node} parent={parent} slot={slot} index={index} />
      {slotsOf(shared.host, node).map(([name, inner]) => (
        <Level key={name} {...shared} nodes={inner} parent={node.id} slot={name} />
      ))}
    </li>
  );
});

/** A pointer's drop at a place; `over` is true while a drag is above it. */
function useDrop(host: StageHost, place: Place, own?: string) {
  const [over, setOver] = useState(false);
  return {
    over,
    on: {
      onDragOver: (event: DragEvent) => {
        if (!event.dataTransfer.types.some((type) => type === COMPONENT_DRAG || type === NODE_DRAG)) return;
        event.preventDefault();
        setOver(true);
      },
      onDragLeave: () => setOver(false),
      onDrop: (event: DragEvent) => {
        setOver(false);
        const key = event.dataTransfer.getData(COMPONENT_DRAG);
        const id = event.dataTransfer.getData(NODE_DRAG);
        if (key === '' && id === '') return;
        event.preventDefault();
        endDrag();
        if (key !== '') dropComponent(host, key, place);
        else if (id !== own) dropNode(host, id, place);
      },
    },
  };
}

function End({ host, place }: { readonly host: StageHost; readonly place: Place }): ReactNode {
  const { over, on } = useDrop(host, place);
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: a pointer's drop target; keys move a node with Alt and the arrows.
    <div className={cn('min-h-1.5 rounded', over && 'bg-primary')} {...on} />
  );
}

/** Where the keys go on when a row leaves with all it holds: the next row, or the one before. */
function besides(row: HTMLElement | null): HTMLElement | null {
  const leaving = row?.closest('li');
  const rows = [...(row?.closest(LIST)?.querySelectorAll<HTMLElement>(ROW) ?? [])];
  const at = row === null ? -1 : rows.indexOf(row);
  return rows.slice(at + 1).find((one) => leaving?.contains(one) !== true) ?? rows[at - 1] ?? null;
}

function Row({ host, testIds, extras, afterLast, node, parent, slot, index }: ItemProps): ReactNode {
  const button = useRef<HTMLButtonElement>(null);
  const [open, setOpen] = useState(false);
  const pressed = useSyncExternalStore(host.subscribe, () => host.selected === node.id);
  const own = useSyncExternalStore(host.subscribe, () => host.nameOf?.(node));
  const component = node.kind === 'component' ? host.component(node.type) : undefined;
  const kind = node.kind === 'component' ? (component?.displayName ?? node.type) : host.text('text');
  const name = own ?? kind;
  const place = { parent, slot, index };
  const { over, on } = useDrop(host, place, node.id);

  const places = {
    up: () => siblingPlace(host.definition, node.id, -1),
    down: () => siblingPlace(host.definition, node.id, 1),
    out: () => outPlace(host.definition, node.id),
    in: () => intoPlace(host, node.id),
  };
  const go = (to: Place | null): void => {
    if (to === null) return;
    host.edit((tree) => moveNode(tree, node.id, to), host.text('moved', { name }));
    requestAnimationFrame(() => {
      // A node moved to another holder is another row.
      const list = button.current?.closest(LIST) ?? document;
      list.querySelector<HTMLElement>(`[data-kn-outline-row][data-node="${CSS.escape(node.id)}"]`)?.focus();
    });
  };
  const remove = (): void => {
    const list = button.current?.closest<HTMLElement>(LIST);
    const next = besides(button.current) ?? afterLast?.() ?? list;
    host.edit((tree) => removeNode(tree, node.id), host.text('removed', { name }));
    host.select(null);
    requestAnimationFrame(() => next?.focus());
  };
  const duplicate = (): void => {
    const copied = duplicateNode(host.definition, node.id);
    if (copied === undefined) return;
    host.edit((tree) => duplicateNode(tree, node.id)?.definition ?? tree, host.text('duplicated', { name }));
    host.select(copied.id);
  };
  const press = (event: KeyboardEvent): void => {
    const to = { ArrowUp: places.up, ArrowDown: places.down, ArrowLeft: places.out, ArrowRight: places.in }[event.key];
    if (event.altKey && to !== undefined) go(to());
    else if (event.key === 'Delete' || event.key === 'Backspace') remove();
    else if (event.key === 'Escape') host.select(null);
    else return;
    event.preventDefault();
  };
  /** Made when the menu opens: what can be done depends on the whole page. */
  const actions = (): readonly MenuItem[] => [
    ...(['up', 'down', 'in', 'out'] as const).map((way) => ({
      key: way,
      label: host.text(way),
      disabled: places[way]() === null,
      onSelect: () => go(places[way]()),
    })),
    ...(extras?.actions?.(node, place) ?? []),
    { key: 'duplicate', label: host.text('duplicate'), icon: 'copy', onSelect: duplicate },
    {
      key: 'delete',
      label: host.text('delete'),
      icon: 'trash',
      tone: 'danger' as const,
      movesFocus: true,
      onSelect: remove,
    },
  ];
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: a pointer's drop target; keys move a node with Alt and the arrows.
    <div
      className={cn(
        'flex items-center rounded',
        over && 'border-t-2 border-t-primary',
        pressed && 'bg-accent',
        node.visible === false && 'opacity-50',
      )}
      {...on}
    >
      <button
        ref={button}
        type="button"
        draggable
        data-testid={testIds.row(node.id)}
        data-kn-outline-row
        data-node={node.id}
        aria-pressed={pressed}
        className="flex min-w-0 flex-1 items-center gap-2 px-2 py-1 text-left text-sm"
        onClick={() => host.select(pressed ? null : node.id)}
        onKeyDown={press}
        onDragStart={(event) => {
          event.stopPropagation();
          event.dataTransfer.setData(NODE_DRAG, node.id);
          event.dataTransfer.effectAllowed = 'move';
          startDrag({ node: node.id });
        }}
        onDragEnd={endDrag}
      >
        <Icon name={component?.icon ?? 'square'} />
        <span className="truncate">{name}</span>
        {own === undefined ? null : <span className="sr-only">{kind}</span>}
        {extras?.Mark === undefined ? null : <extras.Mark node={node} />}
      </button>
      {extras?.Beside === undefined ? null : <extras.Beside node={node} />}
      <Menu
        testId={testIds.menu}
        trigger={
          <Button size="icon" variant="ghost" className="size-6" aria-label={host.text('actions', { name })}>
            <Icon name="ellipsis" />
          </Button>
        }
        onOpenChange={setOpen}
        items={open ? actions() : []}
      />
    </div>
  );
}
