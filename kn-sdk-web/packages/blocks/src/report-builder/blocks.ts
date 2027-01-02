// The blocks a report's page may hold (kn-dev specs p11/02 R24, p11/04 R22), as the stage needs them.
// The server's checker is what admits them; `blocks.test.ts` keeps the versions the catalogs'.
import type { StageComponent } from '../design/host.ts';
import type { Block } from './types.ts';

export type BlockType = Block['type'];

/** The blocks the palette offers, in its order; `kn.tab` comes with its tabs. */
export const PALETTE = [
  'kn.stat',
  'kn.chart',
  'kn.data-table',
  'kn.pivot',
  'kn.text',
  'kn.grid',
  'kn.card',
  'kn.section',
  'kn.tabs',
] as const satisfies readonly BlockType[];

interface BlockFacts {
  readonly version: string;
  readonly icon: string;
  /** Where its blocks stand; none holds no other. */
  readonly slot?: string;
  readonly accepts?: readonly BlockType[];
  /** The prop whose text is edited in place. */
  readonly inline?: string;
}

export const BLOCKS: Readonly<Record<BlockType, BlockFacts>> = {
  'kn.stat': { version: '1.6.0', icon: 'hash', inline: 'label' },
  'kn.chart': { version: '1.5.0', icon: 'chart-column' },
  'kn.data-table': { version: '1.5.0', icon: 'table' },
  'kn.pivot': { version: '1.0.0', icon: 'table-2' },
  'kn.text': { version: '1.0.0', icon: 'text' },
  'kn.grid': { version: '1.1.0', icon: 'columns-2', slot: 'children' },
  'kn.card': { version: '2.2.0', icon: 'square', slot: 'children', inline: 'title' },
  'kn.section': { version: '1.2.0', icon: 'layout-grid', slot: 'children', inline: 'title' },
  'kn.tabs': { version: '2.1.0', icon: 'folder', slot: 'tabs', accepts: ['kn.tab'] },
  'kn.tab': { version: '1.2.0', icon: 'folder', slot: 'children' },
};

export const isBlockType = (key: string): key is BlockType => Object.hasOwn(BLOCKS, key);

/** A block as the stage reads it: only the slot with its content, so nothing lands beside a title. */
export function stageComponent(type: BlockType, displayName: string): StageComponent {
  const { version, slot, accepts, inline, icon } = BLOCKS[type];
  return {
    key: type,
    displayName,
    icon,
    version,
    slots: slot === undefined ? [] : [{ name: slot, multiple: true, accepts: accepts ?? OUTSIDE_TABS }],
    inline,
  };
}

/** Anything but a lone tab. */
const OUTSIDE_TABS: readonly BlockType[] = PALETTE;
