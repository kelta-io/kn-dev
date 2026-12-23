import type { ViewDefinition } from '@kn/sdk';
import { describe, expect, it } from 'vitest';
import {
  COALESCE_MS,
  type ComponentNode,
  commit,
  duplicateNode,
  EMPTY_DEFINITION,
  insertNode,
  isWithin,
  locate,
  moveNode,
  newNodeId,
  outPlace,
  pointerTarget,
  redo,
  removeNode,
  siblingPlace,
  startHistory,
  UNDO_DEPTH,
  undo,
  walk,
} from './model.ts';

const nodeAt = (definition: ViewDefinition, id: string): ComponentNode =>
  locate(definition, id)?.node as unknown as ComponentNode;

const node = (id: string, children: readonly ComponentNode[] = []): ComponentNode => ({
  kind: 'component',
  id,
  type: 'kn.section',
  componentVersion: '1.0.0',
  props: {},
  slots: children.length === 0 ? {} : { children: [...children] },
  events: {},
});

const TREE: ViewDefinition = {
  ...EMPTY_DEFINITION,
  nodes: [node('a', [node('b'), node('c', [node('d')])]), node('e')],
};
const order = (definition: ViewDefinition, parent?: string): readonly string[] => {
  const nodes = parent === undefined ? definition.nodes : (nodeAt(definition, parent).slots.children ?? []);
  return nodes.map((item) => item.id);
};

describe('tree edits', () => {
  it('inserts into a slot at an index and removes, leaving no empty slot', () => {
    const added = insertNode(TREE, { parent: 'a', slot: 'children', index: 1 }, node('x'));
    expect(order(added, 'a')).toEqual(['b', 'x', 'c']);
    const gone = removeNode(removeNode(TREE, 'b'), 'c');
    expect(nodeAt(gone, 'a').slots).toEqual({});
    expect(order(TREE, 'a')).toEqual(['b', 'c']);
  });

  it('moves within a list by its final place, and across lists', () => {
    expect(order(moveNode(TREE, 'b', { parent: 'a', slot: 'children', index: 2 }), 'a')).toEqual(['c', 'b']);
    const moved = moveNode(TREE, 'd', { parent: null, slot: null, index: 0 });
    expect(order(moved)).toEqual(['d', 'a', 'e']);
  });

  it('a node never moves into its own subtree', () => {
    expect(isWithin(TREE, 'd', 'a')).toBe(true);
    expect(moveNode(TREE, 'a', { parent: 'd', slot: 'children', index: 0 })).toBe(TREE);
    expect(moveNode(TREE, 'c', { parent: 'c', slot: 'children', index: 0 })).toBe(TREE);
  });

  it('steps a node up, down and out', () => {
    expect(siblingPlace(TREE, 'b', -1)).toBeNull();
    expect(order(moveNode(TREE, 'c', siblingPlace(TREE, 'c', -1) as never), 'a')).toEqual(['c', 'b']);
    expect(order(moveNode(TREE, 'b', siblingPlace(TREE, 'b', 1) as never), 'a')).toEqual(['c', 'b']);
    expect(outPlace(TREE, 'a')).toBeNull();
    expect(order(moveNode(TREE, 'b', outPlace(TREE, 'b') as never))).toEqual(['a', 'b', 'e']);
  });

  it('new ids are unique in the view', () => {
    const taken: ViewDefinition = {
      ...EMPTY_DEFINITION,
      nodes: [node('section'), { kind: 'text', id: 'section2', value: 'x' }],
    };
    expect(newNodeId(taken, 'kn.section')).toBe('section3');
    expect(newNodeId(EMPTY_DEFINITION, 'kn.page-header')).toBe('pageheader');
  });

  it('a pointer names its deepest node and the field past it', () => {
    expect(pointerTarget(TREE, '/nodes/0/slots/children/1/slots/children/0/props/title')).toEqual({
      node: 'd',
      field: '/props/title',
    });
    expect(pointerTarget(TREE, '/nodes/1')).toEqual({ node: 'e', field: null });
    expect(pointerTarget(TREE, '/sources/rows')).toEqual({ node: null, field: null });
  });
});

describe('undo', () => {
  const edit = (id: string): ViewDefinition => ({ ...EMPTY_DEFINITION, nodes: [node(id)] });

  it('undoes and redoes the whole definition', () => {
    const edited = commit(startHistory(TREE), edit('x'), 0);
    expect(undo(edited).present).toBe(TREE);
    expect(redo(undo(edited)).present.nodes[0]?.id).toBe('x');
  });

  it('merges edits inside the window into one step', () => {
    const first = commit(startHistory(TREE), edit('x'), 1000);
    const second = commit(first, edit('y'), 1000 + COALESCE_MS - 1);
    expect(second.past).toHaveLength(1);
    expect(commit(second, edit('z'), 1000 + 2 * COALESCE_MS).past).toHaveLength(2);
  });

  it('keeps a whole edit a step of its own, before and after typing', () => {
    const typed = commit(startHistory(TREE), edit('x'), 1000);
    const whole = commit(typed, edit('y'), 1001, true);
    expect(whole.past).toHaveLength(2);
    expect(commit(whole, edit('z'), 1002, true).past).toHaveLength(3);
    expect(commit(whole, edit('z'), 1002).past).toHaveLength(3);
  });

  it('keeps fifty steps, and a new edit drops the redo list', () => {
    let history = startHistory(TREE);
    for (let step = 0; step < UNDO_DEPTH + 10; step += 1) {
      history = commit(history, edit(`n${step}`), step * COALESCE_MS * 2);
    }
    expect(history.past).toHaveLength(UNDO_DEPTH);
    expect(commit(undo(history), edit('new'), 1e9).future).toEqual([]);
  });
});

describe('duplicateNode (spec p2/35 R30)', () => {
  const leaf = (id: string, children: ComponentNode[] = []): ComponentNode => ({
    kind: 'component',
    id,
    type: 'kn.section',
    componentVersion: '1.0.0',
    props: { title: id },
    slots: children.length > 0 ? { children } : {},
    events: {},
  });
  const base = { schemaVersion: 1, state: {}, sources: {}, actions: {} };

  it('copies the node and everything under it with new ids, right after the original', () => {
    const definition = { ...base, nodes: [leaf('a', [leaf('b')]), leaf('c')] } as unknown as ViewDefinition;
    const copy = duplicateNode(definition, 'a');
    expect(copy).toBeDefined();
    const ids = [...walk(copy?.definition as ViewDefinition)].map(({ node }) => node.id);
    expect(ids).toEqual(['a', 'b', 'a2', 'b2', 'c']);
    expect(copy?.id).toBe('a2');
    expect(new Set(ids).size).toBe(ids.length);
  });

  it('answers nothing for an unknown id and leaves its input alone', () => {
    const definition = { ...base, nodes: [leaf('a')] } as unknown as ViewDefinition;
    expect(duplicateNode(definition, 'missing')).toBeUndefined();
    duplicateNode(definition, 'a');
    expect(definition.nodes).toHaveLength(1);
  });
});
