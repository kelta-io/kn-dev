/** The report's blocks as a list, on the layout and the PDF screen (kn-dev specs p11/04 R22, R35, p11/05 R28). */
import { Button, cn, Icon, Menu } from '@kn/ui';
import { type DragEvent, type KeyboardEvent, type ReactNode, useMemo, useRef, useState } from 'react';
import {
  COMPONENT_DRAG,
  type ComponentNode,
  dropComponent,
  dropNode,
  duplicateNode,
  endDrag,
  intoPlace,
  moveNode,
  NODE_DRAG,
  outPlace,
  type Place,
  removeNode,
  siblingPlace,
  startDrag,
} from '../design/index.ts';
import { BLOCKS, type BlockType } from './blocks.ts';
import { useBuilder, useBuilderT, useStore } from './context.tsx';
import { useDatasetName } from './DatasetMenu.tsx';
import { startsPage } from './paper.ts';
import { headingOf, ReportStage, type StageWords } from './stage.ts';
import type { Block } from './types.ts';

export const shortName = (type: string): string => type.replace('kn.', '');

/** The stage over this builder's store; its words follow the page's language. */
export function useStage(): ReportStage {
  const t = useBuilderT();
  const store = useStore();
  const nameOf = useDatasetName();
  const latest = useRef({ t, nameOf });
  latest.current = { t, nameOf };
  return useMemo(() => {
    const say = (key: string, params?: Readonly<Record<string, string | number>>): string =>
      latest.current.t(key, params);
    const words: StageWords = {
      text: (key, params) => say(`blocks.reportBuilder.stage.${key}`, params),
      name: (type) => say(`blocks.reportBuilder.block.${shortName(type)}`),
      newText: () => say('blocks.reportBuilder.newText'),
      newTab: (n) => say('blocks.reportBuilder.newTab', { n }),
      cannot: (type) =>
        say('blocks.reportBuilder.cannotDraw', { name: say(`blocks.reportBuilder.block.${shortName(type)}`) }),
      title: (dataset) => (dataset === undefined ? '' : latest.current.nameOf(dataset)),
    };
    return new ReportStage(store, words);
  }, [store]);
}

/** The blocks as a list: what the stage does with a pointer, this does with keys too (R22, R35). */
export function Outline({ stage }: { readonly stage: ReportStage }): ReactNode {
  const t = useBuilderT();
  useBuilder();
  const { nodes } = stage.definition;
  return (
    <section aria-label={t('blocks.reportBuilder.outline.title')} className="flex min-w-0 flex-col gap-2">
      <h2 className="m-0 font-medium text-sm">{t('blocks.reportBuilder.outline.title')}</h2>
      {nodes.length === 0 ? (
        <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.outline.empty')}</p>
      ) : (
        <div data-testid="kn-report-builder-outline">
          <Level stage={stage} nodes={nodes as readonly ComponentNode[]} parent={null} slot={null} />
        </div>
      )}
    </section>
  );
}

interface LevelProps {
  readonly stage: ReportStage;
  readonly nodes: readonly ComponentNode[];
  readonly parent: string | null;
  readonly slot: string | null;
}

function Level({ stage, nodes, parent, slot }: LevelProps): ReactNode {
  return (
    <ul
      className={cn('m-0 flex list-none flex-col gap-0.5 p-0', parent !== null && 'ms-3 border-border border-s ps-2')}
    >
      {nodes.map((node, index) => (
        <li key={node.id}>
          <Row stage={stage} node={node} place={{ parent, slot, index }} />
          {Object.entries(node.slots).map(([name, inner]) =>
            inner.length === 0 ? null : (
              <Level key={name} stage={stage} nodes={inner as readonly ComponentNode[]} parent={node.id} slot={name} />
            ),
          )}
        </li>
      ))}
    </ul>
  );
}

/** Where the keys go on when a row leaves with all it holds: the next row, the one before, or the palette. */
function besides(row: HTMLElement | null): HTMLElement | null {
  const leaving = row?.closest('li');
  const screen = row?.closest('[data-testid$="-screen"]');
  const rows = [...(screen?.querySelectorAll<HTMLElement>('[data-testid="kn-report-builder-outline-item"]') ?? [])];
  const at = row === null ? -1 : rows.indexOf(row);
  const after = rows.slice(at + 1).find((one) => leaving?.contains(one) !== true);
  return after ?? rows[at - 1] ?? screen?.querySelector<HTMLElement>('[data-testid="kn-report-builder-block"]') ?? null;
}

function Row({
  stage,
  node,
  place,
}: {
  readonly stage: ReportStage;
  readonly node: ComponentNode;
  readonly place: Place;
}): ReactNode {
  const t = useBuilderT();
  const store = useStore();
  const [over, setOver] = useState(false);
  const button = useRef<HTMLButtonElement>(null);
  const typeName = t(`blocks.reportBuilder.block.${shortName(node.type)}`);
  const heading = headingOf(node as unknown as Block);
  const name = heading ?? typeName;
  const pressed = stage.selected === node.id;
  const go = (to: Place | null): void => {
    if (to === null) return;
    stage.edit((tree) => moveNode(tree, node.id, to), stage.text('moved', { name }));
    requestAnimationFrame(() => button.current?.focus());
  };
  const places = {
    up: siblingPlace(stage.definition, node.id, -1),
    down: siblingPlace(stage.definition, node.id, 1),
    out: outPlace(stage.definition, node.id),
    in: intoPlace(stage, node.id),
  };
  const remove = (): void => {
    const next = besides(button.current);
    stage.edit((tree) => removeNode(tree, node.id), stage.text('removed', { name }));
    stage.select(null);
    requestAnimationFrame(() => next?.focus());
  };
  const duplicate = (): void => {
    const copied = duplicateNode(stage.definition, node.id);
    if (copied === undefined || copied === null) return;
    stage.edit((tree) => ({ ...tree, nodes: copied.definition.nodes }), stage.text('duplicated', { name }));
    stage.select(copied.id);
  };
  const breaks = startsPage(store.report, node.id);
  const press = (event: KeyboardEvent): void => {
    const to = { ArrowUp: places.up, ArrowDown: places.down, ArrowLeft: places.out, ArrowRight: places.in }[event.key];
    if (event.altKey && to !== undefined) go(to);
    else if (event.key === 'Delete' || event.key === 'Backspace') remove();
    else if (event.key === 'Escape') stage.select(null);
    else return;
    event.preventDefault();
  };
  const drop = (event: DragEvent): void => {
    setOver(false);
    const key = event.dataTransfer.getData(COMPONENT_DRAG);
    const id = event.dataTransfer.getData(NODE_DRAG);
    if (key === '' && id === '') return;
    event.preventDefault();
    endDrag();
    if (key !== '') dropComponent(stage, key, place);
    else if (id !== node.id) dropNode(stage, id, place);
  };
  return (
    // biome-ignore lint/a11y/noStaticElementInteractions: a pointer's drop target; keys move a block with Alt and the arrows.
    <div
      className={cn('flex items-center rounded', over && 'border-t-2 border-t-primary', pressed && 'bg-accent')}
      onDragOver={(event) => {
        if (!event.dataTransfer.types.some((type) => type === COMPONENT_DRAG || type === NODE_DRAG)) return;
        event.preventDefault();
        setOver(true);
      }}
      onDragLeave={() => setOver(false)}
      onDrop={drop}
    >
      <button
        ref={button}
        type="button"
        draggable
        data-testid="kn-report-builder-outline-item"
        data-node={node.id}
        aria-pressed={pressed}
        className="flex min-w-0 flex-1 items-center gap-2 px-2 py-1 text-left text-sm"
        onClick={() => stage.select(pressed ? null : node.id)}
        onKeyDown={press}
        onDragStart={(event) => {
          event.stopPropagation();
          event.dataTransfer.setData(NODE_DRAG, node.id);
          event.dataTransfer.effectAllowed = 'move';
          startDrag({ node: node.id });
        }}
        onDragEnd={endDrag}
      >
        <Icon name={BLOCKS[node.type as BlockType]?.icon ?? 'square'} />
        <span className="truncate">{name}</span>
        {heading === undefined ? null : <span className="sr-only">{typeName}</span>}
        {breaks ? (
          <span data-testid="kn-report-builder-break" className="ms-auto inline-flex text-muted-fg">
            <Icon name="file-plus-corner" />
            <span className="sr-only">{t('blocks.reportBuilder.pdf.breaks')}</span>
          </span>
        ) : null}
      </button>
      <Menu
        testId="kn-report-builder-outline-menu"
        trigger={
          <Button
            size="icon"
            variant="ghost"
            className="size-6"
            aria-label={t('blocks.reportBuilder.outline.menu', { name })}
          >
            <Icon name="ellipsis" />
          </Button>
        }
        items={[
          ...(['up', 'down', 'in', 'out'] as const).map((way) => ({
            key: way,
            label: stage.text(way),
            disabled: places[way] === null,
            onSelect: () => go(places[way]),
          })),
          {
            key: 'break',
            label: t(breaks ? 'blocks.reportBuilder.pdf.noBreak' : 'blocks.reportBuilder.pdf.break'),
            icon: 'file-plus-corner',
            testId: 'kn-report-builder-outline-break',
            // The first block stands on a new page anyway.
            disabled: !breaks && place.parent === null && place.index === 0,
            onSelect: () =>
              store.startPage(
                node.id,
                !breaks,
                t(breaks ? 'blocks.reportBuilder.pdf.noBreakSaid' : 'blocks.reportBuilder.pdf.breakSaid', { name }),
              ),
          },
          { key: 'duplicate', label: stage.text('duplicate'), icon: 'copy', onSelect: duplicate },
          {
            key: 'delete',
            label: stage.text('delete'),
            icon: 'trash',
            tone: 'danger' as const,
            movesFocus: true,
            onSelect: remove,
          },
        ]}
      />
    </div>
  );
}
