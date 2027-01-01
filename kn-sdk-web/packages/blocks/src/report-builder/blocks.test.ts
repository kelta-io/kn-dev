import { describe, expect, it } from 'vitest';
import ui from '../../../ui/catalog.json' with { type: 'json' };
import blocks from '../../catalog.json' with { type: 'json' };
import { BLOCKS, type BlockType, isBlockType, PALETTE, stageComponent } from './blocks.ts';

const catalog = new Map(
  ([...ui, ...blocks] as readonly { key: string; version: string; slots: readonly { name: string }[] }[]).map((one) => [
    one.key,
    one,
  ]),
);

describe('the blocks of a page', () => {
  it.each(Object.keys(BLOCKS) as BlockType[])('%s is at its catalog version, with that slot', (type) => {
    const entry = catalog.get(type);
    expect(BLOCKS[type].version).toBe(entry?.version);
    const { slot } = BLOCKS[type];
    if (slot !== undefined) expect(entry?.slots.map(({ name }) => name)).toContain(slot);
  });

  it('a tab stands in tabs only, and comes with them', () => {
    expect(PALETTE).not.toContain('kn.tab');
    expect(stageComponent('kn.tabs', 'Tabs').slots[0]?.accepts).toEqual(['kn.tab']);
    expect(stageComponent('kn.card', 'Card').slots[0]?.accepts).not.toContain('kn.tab');
    expect(isBlockType('kn.button')).toBe(false);
  });
});
