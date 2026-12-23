// The stage's editing layer (spec p2/35 R29–R33). It sits over the runtime's own drawing and adds
// only marks: a hover outline with the node's name, a toolbar on the selection, the drop line while
// a drag is over the stage, and an in-place text field. It never changes the page's layout (R29): it
// is absolutely positioned and takes no pointer except on its own controls, and it measures only the
// hovered node, the selected node and, during a drag, the nodes the drop target is found among.
import { Button, Input, useT } from '@kn/ui';
import { type ReactNode, type RefObject, useCallback, useEffect, useRef, useState } from 'react';
import { useBuilder, useBuilderStore } from './context.tsx';
import {
  COMPONENT_DRAG,
  descriptorOf,
  dragging,
  dragRefused,
  dropComponent,
  dropNode,
  endDrag,
  intoPlace,
  NODE_DRAG,
  startDrag,
} from './edits.ts';
import {
  type ComponentNode,
  duplicateNode,
  locate,
  moveNode,
  outPlace,
  type Place,
  removeNode,
  siblingPlace,
  updateNode,
} from './model.ts';
import { drawnBox } from './stageBox.ts';
import { type Box, type DropTarget, dropTarget, type StageBox } from './stageDrop.ts';

const NODE = '[data-testid^="view-node-"]';

/** The node a pointer event is over, by the runtime's own test id. */
function nodeIdOf(target: EventTarget | null): string | null {
  const element = target instanceof Element ? target.closest(NODE) : null;
  const id = element?.getAttribute('data-testid')?.slice('view-node-'.length);
  return id === undefined || id === '' ? null : id;
}

/** Where a selected node that draws nothing has its toolbar: the stage's corner. */
const CORNER: Box = { left: 0, top: 0, right: 0, bottom: 0 };

const nodeOf = (surface: HTMLElement, id: string): Element | null =>
  surface.querySelector(`[data-testid="view-node-${CSS.escape(id)}"]`);

/** A node's box on the stage, relative to the stage; null when the node draws nothing. */
function measure(surface: HTMLElement, id: string): Box | null {
  const element = nodeOf(surface, id);
  const at = element === null ? null : drawnBox(element);
  if (at === null) {
    return null;
  }
  const origin = surface.getBoundingClientRect();
  return {
    left: at.left - origin.left,
    top: at.top - origin.top,
    right: at.right - origin.left,
    bottom: at.bottom - origin.top,
  };
}

const style = (box: Box) => ({
  left: box.left,
  top: box.top,
  width: box.right - box.left,
  height: box.bottom - box.top,
});

/** The props a descriptor marks `x-kn-inline`, in order (R33). */
function inlineProps(propsSchema: Readonly<Record<string, unknown>> | undefined): string[] {
  const properties = (propsSchema?.properties ?? {}) as Readonly<Record<string, Readonly<Record<string, unknown>>>>;
  return Object.entries(properties)
    .filter(([, schema]) => schema['x-kn-inline'] === true)
    .map(([name]) => name);
}

interface Inline {
  readonly id: string;
  readonly prop: string;
  readonly message: string | null;
  readonly value: string;
  readonly box: Box;
}

interface Over {
  readonly target: DropTarget;
  readonly refused: boolean;
  readonly into: Box | null;
}

export function StageOverlay({ surface }: { readonly surface: RefObject<HTMLDivElement | null> }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  const root = useRef<HTMLDivElement>(null);
  const selected = useBuilder((state) => state.selected);
  const definition = useBuilder((state) => state.history.present);
  const [hover, setHover] = useState<string | null>(null);
  const [over, setOver] = useState<Over | null>(null);
  const [inline, setInline] = useState<Inline | null>(null);
  const [, measured] = useState(0);

  // The stage draws on its own schedule (reads, resizes): measure again when it changes, not on
  // every render, and never for the overlay's own marks.
  useEffect(() => {
    const element = surface.current;
    if (element === null) {
      return;
    }
    let frame = 0;
    const again = () => {
      cancelAnimationFrame(frame);
      frame = requestAnimationFrame(() => measured((count) => count + 1));
    };
    const resize = new ResizeObserver(again);
    resize.observe(element);
    const mutation = new MutationObserver((records) => {
      if (records.some((record) => !root.current?.contains(record.target))) {
        again();
      }
    });
    mutation.observe(element, { childList: true, subtree: true });
    return () => {
      cancelAnimationFrame(frame);
      resize.disconnect();
      mutation.disconnect();
    };
  }, [surface]);

  const target = useCallback(
    (event: DragEvent, element: HTMLElement): Over => {
      const origin = element.getBoundingClientRect();
      const boxes: StageBox[] = [];
      for (const node of element.querySelectorAll(NODE)) {
        const id = nodeIdOf(node);
        const box = id === null ? null : measure(element, id);
        if (id !== null && box !== null) {
          boxes.push({ id, ...box });
        }
      }
      const found = dropTarget(
        { x: event.clientX - origin.left, y: event.clientY - origin.top },
        boxes,
        store.definition,
        (node) =>
          node.kind === 'component' ? (descriptorOf(store, node.type)?.slots.map((slot) => slot.name) ?? []) : [],
        { left: 0, top: 0, right: origin.width, bottom: origin.height },
      );
      return {
        target: found,
        refused: dragRefused(store, found.place),
        into: found.into === null ? null : measure(element, found.into),
      };
    },
    [store],
  );

  useEffect(() => {
    const element = surface.current;
    if (element === null) {
      return;
    }
    const carrying = (event: DragEvent) =>
      dragging.key !== null ||
      dragging.node !== null ||
      [COMPONENT_DRAG, NODE_DRAG].some((type) => event.dataTransfer?.types.includes(type));
    const onMove = (event: PointerEvent) => setHover(nodeIdOf(event.target));
    const onLeave = () => setHover(null);
    const onOver = (event: DragEvent) => {
      if (carrying(event)) {
        event.preventDefault();
        setOver(target(event, element));
      }
    };
    const onDragLeave = (event: DragEvent) => {
      if (!(event.relatedTarget instanceof Node) || !element.contains(event.relatedTarget)) {
        setOver(null);
      }
    };
    const onDrop = (event: DragEvent) => {
      if (!carrying(event)) {
        return;
      }
      event.preventDefault();
      const { place } = target(event, element).target;
      setOver(null);
      const key = event.dataTransfer?.getData(COMPONENT_DRAG) ?? '';
      const id = event.dataTransfer?.getData(NODE_DRAG) ?? '';
      if (key !== '') {
        dropComponent(store, key, place, t);
      } else if (id !== '') {
        dropNode(store, id, place, t);
      }
      endDrag();
    };
    const onDouble = (event: MouseEvent) => {
      const id = nodeIdOf(event.target);
      const found = id === null ? undefined : locate(store.definition, id);
      if (id === null || found?.node.kind !== 'component') {
        return;
      }
      const node = found.node;
      const [prop] = inlineProps(descriptorOf(store, node.type)?.propsSchema);
      if (prop === undefined) {
        return;
      }
      store.select(id);
      const value = node.props[prop];
      const message =
        typeof value === 'object' && value !== null && typeof (value as { $message?: unknown }).$message === 'string'
          ? String((value as { $message: string }).$message)
          : null;
      const box = measure(element, id);
      if (box !== null && (typeof value === 'string' || message !== null)) {
        setInline({
          id,
          prop,
          message,
          value: message === null ? String(value) : (store.copyText(message) ?? message),
          box,
        });
      } else {
        // A prop bound to state, a source or a formula is edited in the inspector (R33).
        requestAnimationFrame(() => document.getElementById(`builder-prop-${id}-${prop}`)?.focus());
      }
    };
    element.addEventListener('pointermove', onMove);
    element.addEventListener('pointerleave', onLeave);
    element.addEventListener('dragover', onOver);
    element.addEventListener('dragleave', onDragLeave);
    element.addEventListener('drop', onDrop);
    element.addEventListener('dblclick', onDouble);
    return () => {
      element.removeEventListener('pointermove', onMove);
      element.removeEventListener('pointerleave', onLeave);
      element.removeEventListener('dragover', onOver);
      element.removeEventListener('dragleave', onDragLeave);
      element.removeEventListener('drop', onDrop);
      element.removeEventListener('dblclick', onDouble);
    };
  }, [surface, store, t, target]);

  const element = surface.current;
  const nameOf = (id: string): string => {
    const node = locate(definition, id)?.node;
    return node?.kind === 'component'
      ? (descriptorOf(store, node.type)?.displayName ?? node.type)
      : t('core.builder.text');
  };
  const hovered = hover !== null && hover !== selected && element !== null ? measure(element, hover) : null;
  const chosen =
    selected !== null && element !== null && nodeOf(element, selected) !== null
      ? (measure(element, selected) ?? CORNER)
      : null;

  const commit = (text: string) => {
    if (inline === null) {
      return;
    }
    const { id, prop, message } = inline;
    setInline(null);
    if (message !== null) {
      store.setCopy(message, text);
    } else {
      store.edit(
        (current) =>
          updateNode(current, id, (old) => ({
            ...(old as ComponentNode),
            props: { ...(old as ComponentNode).props, [prop]: text },
          })),
        t('core.builder.inlineEdit', { name: nameOf(id) }),
      );
    }
  };

  return (
    <div ref={root} className="pointer-events-none absolute inset-0" data-testid="builder-stage-overlay">
      {hovered !== null && hover !== null && (
        <div
          className="absolute rounded-sm border border-dashed border-primary"
          style={style(hovered)}
          data-testid="builder-hover"
        >
          <span className="absolute -top-5 left-0 rounded-sm bg-primary px-1 text-xs text-primary-foreground">
            {nameOf(hover)}
          </span>
        </div>
      )}
      {chosen !== null && selected !== null && <Toolbar id={selected} name={nameOf(selected)} box={chosen} />}
      {over !== null && (
        <>
          {over.into !== null && (
            <div
              className={`absolute rounded-sm border-2 ${over.refused ? 'border-destructive' : 'border-primary'}`}
              style={style(over.into)}
            />
          )}
          <div
            data-testid="builder-drop-line"
            data-refused={over.refused}
            className={`absolute h-0.5 ${over.refused ? 'bg-destructive' : 'bg-primary'}`}
            style={{ ...style(over.target.line), height: 2 }}
          />
        </>
      )}
      {inline !== null && (
        <Input
          autoFocus
          className="pointer-events-auto absolute"
          style={{ ...style(inline.box), height: 'auto', minHeight: inline.box.bottom - inline.box.top }}
          aria-label={t('core.builder.inlineEdit', { name: nameOf(inline.id) })}
          defaultValue={inline.value}
          onKeyDown={(event) => {
            if (event.key === 'Enter') {
              event.preventDefault();
              commit(event.currentTarget.value);
            } else if (event.key === 'Escape') {
              event.preventDefault();
              setInline(null);
            }
          }}
          onBlur={(event) => commit(event.currentTarget.value)}
        />
      )}
    </div>
  );
}

/** The selection's tools (R30): the same edits as the inspector's buttons, which stay. */
function Toolbar({ id, name, box }: { readonly id: string; readonly name: string; readonly box: Box }): ReactNode {
  const t = useT();
  const store = useBuilderStore();
  useBuilder((state) => state.history.present);
  const move = (place: Place | null) => {
    if (place !== null) {
      store.edit((definition) => moveNode(definition, id, place), t('core.builder.moved', { name: id }));
    }
  };
  const moves: readonly (readonly [string, string, Place | null])[] = [
    ['core.builder.up', 'core.builder.stageUp', siblingPlace(store.definition, id, -1)],
    ['core.builder.down', 'core.builder.stageDown', siblingPlace(store.definition, id, 1)],
    ['core.builder.in', 'core.builder.stageIn', intoPlace(store, id)],
    ['core.builder.out', 'core.builder.stageOut', outPlace(store.definition, id)],
  ];
  const top = box.top - 34 < 0 ? box.top + 4 : box.top - 34;
  return (
    <div
      role="toolbar"
      aria-label={t('core.builder.stageToolbar')}
      data-testid="builder-node-toolbar"
      className="pointer-events-auto absolute flex gap-1 rounded border border-border bg-surface p-0.5 shadow-e1"
      style={{ left: Math.max(0, box.left), top }}
    >
      <Button
        variant="secondary"
        size="sm"
        draggable
        aria-label={t('core.builder.stageDrag', { name })}
        onDragStart={(event) => {
          event.dataTransfer.setData(NODE_DRAG, id);
          startDrag({ node: id });
        }}
        onDragEnd={endDrag}
      >
        {t('core.builder.drag')}
      </Button>
      {moves.map(([label, aria, place]) => (
        <Button
          key={label}
          variant="secondary"
          size="sm"
          disabled={place === null}
          aria-label={t(aria, { name })}
          onClick={() => move(place)}
        >
          {t(label)}
        </Button>
      ))}
      <Button
        variant="secondary"
        size="sm"
        aria-label={t('core.builder.stageDuplicate', { name })}
        onClick={() => {
          const copy = duplicateNode(store.definition, id);
          if (copy !== undefined) {
            store.edit(() => copy.definition, t('core.builder.duplicated', { name }));
            store.select(copy.id);
          }
        }}
      >
        {t('core.builder.duplicate')}
      </Button>
      <Button
        variant="secondary"
        size="sm"
        aria-label={t('core.builder.stageDelete', { name })}
        onClick={() => {
          store.select(null);
          store.edit((definition) => removeNode(definition, id), t('core.builder.removed', { name: id }));
        }}
      >
        {t('core.builder.delete')}
      </Button>
    </div>
  );
}
