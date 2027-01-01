/**
 * The page of a report (kn-dev spec p11/04 §3 D). The page itself is the editor: the core draws it, live
 * and with the person's own data, and the shared stage lies over it.
 */
import { Button, cn, Icon, Input, Menu, NativeSelect, Skeleton, Textarea } from '@kn/ui';
import {
  type DragEvent,
  type KeyboardEvent,
  type ReactNode,
  useContext,
  useEffect,
  useMemo,
  useRef,
  useState,
} from 'react';
import {
  COMPONENT_DRAG,
  type ComponentNode,
  dropComponent,
  dropNode,
  duplicateNode,
  endDrag,
  intoPlace,
  locate,
  moveNode,
  NODE_DRAG,
  outPlace,
  type Place,
  placeComponent,
  removeNode,
  StageOverlay,
  siblingPlace,
  startDrag,
} from '../design/index.ts';
import { CoreView } from '../view-runtime/CoreView.tsx';
import { CoreRuntimeContext, ReportHeadContext } from '../view-runtime/runtime.ts';
import { BlockInspector } from './BlockInspector.tsx';
import { BLOCKS, type BlockType, PALETTE, stageComponent } from './blocks.ts';
import { useBuilder, useBuilderT, useStore } from './context.tsx';
import { useDatasetName } from './DatasetMenu.tsx';
import { Problems } from './Result.tsx';
import { SidePanel } from './SidePanel.tsx';
import { addPlace, headingOf, ReportStage, type StageWords } from './stage.ts';
import type { Block } from './types.ts';

type Width = 'desktop' | 'phone';

const shortName = (type: string): string => type.replace('kn.', '');

/** The stage over this builder's store; its words follow the page's language. */
function useStage(): ReportStage {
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

export function LayoutScreen(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const stage = useStage();
  const [width, setWidth] = useState<Width>('desktop');
  const { block } = store.state;
  return (
    <div data-testid="kn-report-builder-layout-screen" className="relative flex min-h-0 items-start gap-4">
      <div className="flex w-60 shrink-0 flex-col gap-4">
        <Palette stage={stage} />
        <Outline stage={stage} />
      </div>
      <div className="flex min-w-0 flex-1 flex-col gap-3">
        <div className="flex flex-wrap items-center gap-2">
          <fieldset className="m-0 flex gap-1 border-0 p-0">
            <legend className="sr-only">{t('blocks.reportBuilder.width.label')}</legend>
            {(['desktop', 'phone'] as const).map((one) => (
              <Button
                key={one}
                size="sm"
                variant={width === one ? 'secondary' : 'ghost'}
                aria-pressed={width === one}
                testId={`kn-report-builder-${one}`}
                onClick={() => setWidth(one)}
              >
                <Icon name={one === 'phone' ? 'smartphone' : 'monitor'} />
                {t(`blocks.reportBuilder.width.${one}`)}
              </Button>
            ))}
          </fieldset>
          <span className="text-muted-fg text-xs">{t('blocks.reportBuilder.layout.live')}</span>
          <span data-testid="kn-report-builder-arranged" className="ml-auto text-muted-fg text-xs">
            {store.automatic ? t('blocks.reportBuilder.layout.automatic') : ''}
          </span>
          {store.automatic ? null : (
            <Button
              size="sm"
              variant="ghost"
              testId="kn-report-builder-arrange"
              onClick={() => store.arrangeAutomatically()}
            >
              <Icon name="sparkles" />
              {t('blocks.reportBuilder.layout.arrange')}
            </Button>
          )}
        </div>
        <Problems />
        <Page stage={stage} width={width} />
      </div>
      <SidePanel
        label={t('blocks.reportBuilder.block.settings')}
        open={block !== null}
        onClose={() => store.choose(null)}
      >
        <BlockInspector />
      </SidePanel>
    </div>
  );
}

const WIDTHS: Readonly<Record<Width, string>> = { desktop: 'max-w-none', phone: 'max-w-sm' };

/** The page as the core draws it. Later states of it go to the same session, so nothing blinks (R20). */
function Page({ stage, width }: { readonly stage: ReportStage; readonly width: Width }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const runtime = useContext(CoreRuntimeContext);
  const surface = useRef<HTMLDivElement>(null);
  const [session, setSession] = useState<string | null>(null);
  const now = store.page();
  const text = now === null ? '' : JSON.stringify(now);
  // A definition with an error has no page: the last one that had stays.
  const drawn = useRef('');
  if (text !== '') drawn.current = text;
  const sent = useRef('');
  const first = useRef<object | null>(null);
  if (first.current === null && text !== '') {
    sent.current = text;
    first.current = { reportPage: { given: JSON.parse(text) } };
  }
  useEffect(() => {
    if (runtime === null || session === null || text === '' || text === sent.current) return;
    sent.current = text;
    const next = JSON.parse(text) as { page: Record<string, unknown>; definition: Record<string, unknown> };
    runtime.reportDefinition(session, next.page, next.definition);
  }, [runtime, session, text]);
  const phone = width === 'phone';
  const before = useRef(phone);
  useEffect(() => {
    if (runtime === null || session === null || before.current === phone) return;
    before.current = phone;
    runtime.resize(session, phone ? 'compact' : 'wide');
  }, [runtime, session, phone]);
  const selected = stage.selected;
  useEffect(() => {
    const root = surface.current;
    if (root === null || selected === null) return;
    const mark = (): void => {
      const node = root.querySelector(`[data-testid="view-node-${CSS.escape(selected)}"]`);
      if (node?.hasAttribute('data-layout-selected') === true) return;
      for (const old of root.querySelectorAll('[data-layout-selected]')) old.removeAttribute('data-layout-selected');
      node?.setAttribute('data-layout-selected', '');
    };
    mark();
    const observer = new MutationObserver(mark);
    observer.observe(root, { childList: true, subtree: true });
    return () => {
      observer.disconnect();
      for (const old of root.querySelectorAll('[data-layout-selected]')) old.removeAttribute('data-layout-selected');
    };
  }, [selected]);
  if (first.current === null) {
    return store.checked === null ? <Skeleton className="h-96 w-full" /> : null;
  }
  return (
    <div data-testid="kn-report-builder-page" data-width={width} className="overflow-x-auto rounded-md bg-muted p-4">
      {/* A pointer selects here; the keyboard selects in the Outline (R22). */}
      <div
        ref={surface}
        data-designing
        className={cn('layout-record relative mx-auto w-full bg-bg', WIDTHS[width])}
        onClickCapture={(event) => {
          const target = event.target as Element;
          if (target.closest('[data-testid="builder-stage-overlay"]') !== null) return;
          const id = blockOver(target, stage);
          // The reader's controls work as they will for the reader; only the blocks are edited.
          if (id === null) return;
          event.preventDefault();
          event.stopPropagation();
          stage.select(id);
        }}
      >
        <ReportHeadContext.Provider value={<Head />}>
          <CoreView
            target={first.current as never}
            options={{ preview: true, page: true }}
            onStore={(_, id) => setSession(id)}
          />
        </ReportHeadContext.Provider>
        <StageOverlay surface={surface} host={stage} />
      </div>
      <span className="sr-only">{t('blocks.reportBuilder.layout.pageHint')}</span>
    </div>
  );
}

function blockOver(target: Element, stage: ReportStage): string | null {
  for (let at = target.closest(NODE); at !== null; at = at.parentElement?.closest(NODE) ?? null) {
    const id = at.getAttribute('data-testid')?.slice('view-node-'.length) ?? '';
    if (locate(stage.definition, id) !== undefined) return id;
  }
  return null;
}
const NODE = '[data-testid^="view-node-"]';

/** The report's title and description, edited where they stand (R25). */
function Head(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  return (
    <div className="flex flex-col gap-1">
      <Input
        testId="kn-report-builder-page-title"
        aria-label={t('blocks.reportBuilder.title')}
        className="h-auto border-transparent bg-transparent px-1 font-semibold text-xl hover:border-input-border"
        placeholder={t('blocks.reportBuilder.untitled')}
        maxLength={200}
        value={store.written?.title ?? ''}
        onChange={(event) => store.rename(event.target.value)}
      />
      <Textarea
        testId="kn-report-builder-page-description"
        aria-label={t('blocks.reportBuilder.description')}
        className="min-h-0 border-transparent bg-transparent px-1 text-muted-fg text-sm hover:border-input-border"
        placeholder={t('blocks.reportBuilder.addDescription')}
        rows={1}
        value={store.written?.description ?? ''}
        onChange={(event) => store.describe(event.target.value)}
      />
    </div>
  );
}

function Palette({ stage }: { readonly stage: ReportStage }): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const nameOf = useDatasetName();
  const { report, dataset } = store;
  const nameOfType = (type: BlockType): string => t(`blocks.reportBuilder.block.${shortName(type)}`);
  return (
    <section aria-label={t('blocks.reportBuilder.palette.title')} className="flex flex-col gap-2">
      <h2 className="m-0 font-medium text-sm">{t('blocks.reportBuilder.palette.title')}</h2>
      {(report?.datasets.length ?? 0) < 2 ? null : (
        <NativeSelect
          aria-label={t('blocks.reportBuilder.palette.dataset')}
          testId="kn-report-builder-palette-dataset"
          value={dataset?.key ?? ''}
          onChange={(event) => store.show(event.target.value)}
        >
          {report?.datasets.map((one) => (
            <option key={one.key} value={one.key}>
              {nameOf(one)}
            </option>
          ))}
        </NativeSelect>
      )}
      <div data-testid="kn-report-builder-palette" className="grid grid-cols-2 gap-1.5">
        {PALETTE.map((type) => (
          <button
            key={type}
            type="button"
            draggable
            data-testid="kn-report-builder-block"
            data-block={type}
            className="flex items-center gap-2 rounded-md border border-border bg-surface px-2 py-1.5 text-left text-sm hover:bg-accent"
            onClick={() => placeComponent(stage, stageComponent(type, nameOfType(type)), addPlace(stage, type))}
            onDragStart={(event) => {
              event.dataTransfer.setData(COMPONENT_DRAG, type);
              event.dataTransfer.effectAllowed = 'copy';
              startDrag({ key: type });
            }}
            onDragEnd={endDrag}
          >
            <Icon name={BLOCKS[type].icon} />
            <span className="truncate">{nameOfType(type)}</span>
          </button>
        ))}
      </div>
    </section>
  );
}

/** The blocks as a list: what the stage does with a pointer, this does with keys too (R22, R35). */
function Outline({ stage }: { readonly stage: ReportStage }): ReactNode {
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
  const screen = row?.closest('[data-testid="kn-report-builder-layout-screen"]');
  const rows = [...(screen?.querySelectorAll<HTMLElement>('[data-testid="kn-report-builder-outline-item"]') ?? [])];
  const at = rows.findIndex((one) => one === row);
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
