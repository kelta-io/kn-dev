// Spec p2/35 R31: where a drag over the stage lands, from the nodes' boxes alone.
import type { ViewDefinition } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import type { ComponentNode } from './model.ts';
import { dropTarget, type StageBox } from './stageDrop.ts';

const node = (id: string, children: readonly ComponentNode[] = []): ComponentNode => ({
  kind: 'component',
  id,
  type: children.length > 0 || id === 'box' ? 'kn.section' : 'kn.stat',
  componentVersion: '1.0.0',
  props: {},
  slots: children.length > 0 ? { children: [...children] } : {},
  events: {},
});

const definition = (nodes: readonly ComponentNode[]): ViewDefinition =>
  ({ schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes }) as unknown as ViewDefinition;

const box = (id: string, left: number, top: number, right: number, bottom: number): StageBox => ({
  id,
  left,
  top,
  right,
  bottom,
});

const STAGE = { left: 0, top: 0, right: 400, bottom: 600 };
const slotsOf = (item: { kind: string; type?: string }) => (item.type === 'kn.section' ? ['children'] : []);

// a (0-100), group (110-310) holding x (120-170) and y (180-230), b (320-400)
const TREE = definition([node('a'), node('group', [node('x'), node('y')]), node('b')]);
const BOXES = [
  box('a', 0, 0, 400, 100),
  box('group', 0, 110, 400, 310),
  box('x', 10, 120, 390, 170),
  box('y', 10, 180, 390, 230),
  box('b', 0, 320, 400, 400),
];

describe('dropTarget', () => {
  it('goes before or after a leaf by its midpoint', () => {
    expect(dropTarget({ x: 50, y: 20 }, BOXES, TREE, slotsOf, STAGE).place).toEqual({
      parent: null,
      slot: null,
      index: 0,
    });
    expect(dropTarget({ x: 50, y: 80 }, BOXES, TREE, slotsOf, STAGE).place).toEqual({
      parent: null,
      slot: null,
      index: 1,
    });
  });

  it('goes into a block among its children by their midpoints', () => {
    // Over the block's own padding, between x and y.
    const between = dropTarget({ x: 200, y: 175 }, BOXES, TREE, slotsOf, STAGE);
    expect(between.place).toEqual({ parent: 'group', slot: 'children', index: 1 });
    expect(between.into).toBe('group');
    // Below y's midpoint, still inside the block, goes last.
    expect(dropTarget({ x: 200, y: 280 }, BOXES, TREE, slotsOf, STAGE).place).toEqual({
      parent: 'group',
      slot: 'children',
      index: 2,
    });
  });

  it('goes beside a block when the pointer is near its edge', () => {
    expect(dropTarget({ x: 200, y: 114 }, BOXES, TREE, slotsOf, STAGE).place).toEqual({
      parent: null,
      slot: null,
      index: 1,
    });
    expect(dropTarget({ x: 200, y: 306 }, BOXES, TREE, slotsOf, STAGE).place).toEqual({
      parent: null,
      slot: null,
      index: 2,
    });
  });

  it('draws its line at the boundary it chose', () => {
    const target = dropTarget({ x: 50, y: 80 }, BOXES, TREE, slotsOf, STAGE);
    expect(target.line.top).toBe(100);
    expect(dropTarget({ x: 50, y: 20 }, BOXES, TREE, slotsOf, STAGE).line.top).toBe(0);
  });

  it('goes among the root nodes when the pointer is over none', () => {
    expect(dropTarget({ x: 200, y: 500 }, BOXES, TREE, slotsOf, STAGE).place).toEqual({
      parent: null,
      slot: null,
      index: 3,
    });
    expect(dropTarget({ x: 200, y: 500 }, [], definition([]), slotsOf, STAGE).place).toEqual({
      parent: null,
      slot: null,
      index: 0,
    });
  });

  it('goes into an empty block', () => {
    const tree = definition([node('box')]);
    const target = dropTarget({ x: 200, y: 60 }, [box('box', 0, 0, 400, 120)], tree, slotsOf, STAGE);
    expect(target.place).toEqual({ parent: 'box', slot: 'children', index: 0 });
  });
});
