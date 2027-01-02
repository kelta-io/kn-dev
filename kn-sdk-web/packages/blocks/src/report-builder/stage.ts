// The report's page as the shared stage edits it (kn-dev spec p11/04 R22, R24). A definition leaves out
// what the stage's tree always has (a block's events and its empty slots), so a tree is made of the
// blocks and the blocks are written back without them.
import { clickPlace, slotAccepts } from '../design/edits.ts';
import type { StageHost, StageText } from '../design/host.ts';
import { type BuilderNode, type ComponentNode, locate, type Place, type StageTree } from '../design/tree.ts';
import { BLOCKS, type BlockType, isBlockType, stageComponent } from './blocks.ts';
import { type ChartKind, idsIn, newBlock } from './layout.ts';
import type { BuilderStore } from './store.ts';
import type { Block, Dataset, Shape } from './types.ts';

interface RawBlock {
  readonly id: string;
  readonly type: string;
  readonly slots?: Readonly<Record<string, readonly RawBlock[]>>;
}

const nodeOf = (block: RawBlock): ComponentNode =>
  ({
    ...block,
    events: {},
    slots: Object.fromEntries(Object.entries(block.slots ?? {}).map(([name, inner]) => [name, inner.map(nodeOf)])),
  }) as unknown as ComponentNode;

/** The blocks as the stage's tree. */
export const treeOf = (blocks: readonly Block[]): StageTree =>
  ({ nodes: (blocks as unknown as readonly RawBlock[]).map(nodeOf) }) as StageTree;

/** The tree as a definition writes its blocks. */
export function blocksFrom(tree: StageTree): readonly Block[] {
  const block = (node: StageTree['nodes'][number]): Block => {
    const { events: _events, slots, ...rest } = node as ComponentNode & { readonly events?: unknown };
    const filled = Object.entries(slots).filter(([, inner]) => inner.length > 0);
    return {
      ...rest,
      ...(filled.length === 0
        ? {}
        : { slots: Object.fromEntries(filled.map(([name, inner]) => [name, inner.map(block)])) }),
    } as unknown as Block;
  };
  return tree.nodes.map(block);
}

/** What the stage asks of the page around it. */
export interface StageWords {
  text(key: StageText, params?: Readonly<Record<string, string>>): string;
  /** A block's name in the palette. */
  name(type: BlockType): string;
  /** What a new text says, and a new tab is called. */
  newText(): string;
  newTab(n: number): string;
  /** Why a block cannot draw the open data set. */
  cannot(type: BlockType): string;
  title(dataset: Dataset | undefined): string;
}

/** The stage's builder over the store: its definition keeps its identity until the blocks change. */
export class ReportStage implements StageHost {
  private drawn: { readonly of: string; readonly tree: StageTree } = { of: '', tree: { nodes: [] } };
  /** The kind a chart dropped next begins as. */
  chart: ChartKind | undefined;

  constructor(
    private readonly store: BuilderStore,
    private readonly words: StageWords,
  ) {}

  get definition(): StageTree {
    const { blocks } = this.store;
    const of = JSON.stringify(blocks);
    if (of !== this.drawn.of) this.drawn = { of, tree: treeOf(blocks) };
    return this.drawn.tree;
  }

  get selected(): string | null {
    return this.store.state.block;
  }

  readonly subscribe = (listener: () => void): (() => void) => this.store.subscribe(listener);

  component(key: string) {
    return isBlockType(key) ? stageComponent(key, this.words.name(key)) : undefined;
  }

  nameOf(node: BuilderNode): string | undefined {
    return headingOf(node as unknown as Block);
  }

  select(id: string | null): void {
    this.store.choose(id);
  }

  make(key: string): ComponentNode | null {
    if (!isBlockType(key)) return null;
    const { dataset } = this.store;
    const shape: Shape | undefined = dataset === undefined ? undefined : this.store.shape(dataset.key);
    const block = newBlock(
      {
        type: key,
        shape,
        title: this.words.title(dataset),
        chart: this.chart,
        words: { text: this.words.newText(), tab: (n) => this.words.newTab(n) },
      },
      idsIn(this.store.blocks),
    );
    if (block === undefined) {
      this.store.warn(this.words.cannot(key));
      return null;
    }
    return nodeOf(block as unknown as RawBlock);
  }

  edit(change: <T extends StageTree>(tree: T) => T, announcement?: string): void {
    const before = this.definition;
    this.store.arrange(
      (blocks) => {
        const after = change(before);
        return after === before ? blocks : blocksFrom(after);
      },
      announcement === undefined ? {} : { say: announcement },
    );
  }

  text(key: StageText, params?: Readonly<Record<string, string>>): string {
    return this.words.text(key, params);
  }

  refuse(message: string): void {
    this.store.warn(message);
  }
}

/** A block's own name, for the Outline and the toolbar: its heading, when it has one. */
export function headingOf(block: Block): string | undefined {
  const { inline } = BLOCKS[block.type as BlockType];
  const { title, label } = block.props as { title?: unknown; label?: unknown };
  const own = inline === undefined ? (title ?? label) : (block.props as Record<string, unknown>)[inline];
  return typeof own === 'string' && own !== '' ? own : undefined;
}

/** Where a click in the palette adds a block (R22): into the selected holder, else right after the selection, else last. */
export function addPlace(stage: StageHost, key: string): Place {
  const into = clickPlace(stage, key);
  const { selected } = stage;
  if (into.parent !== null || selected === null) return into;
  // The tab of a selected block takes it as any holder does; the tabs themselves take only tabs.
  for (let at = locate(stage.definition, selected); at !== undefined; ) {
    const place: Place = { parent: at.parent, slot: at.slot, index: at.index + 1 };
    if (place.parent === null || (slotAccepts(stage, place)?.includes(key) ?? true)) return place;
    at = locate(stage.definition, place.parent);
  }
  return into;
}
