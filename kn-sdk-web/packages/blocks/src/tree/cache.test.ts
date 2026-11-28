/** kn-dev spec p2/42 R23: a record change reads again only the child lists it touches. */
import { describe, expect, it } from 'vitest';
import { affectedLists } from './cache.ts';
import type { TreeLevel } from './levels.ts';
import { ROOT, type TreeData } from './model.ts';

const levels: TreeLevel[] = [
  { key: 'template', collection: 'templates', label: 'name' },
  { key: 'stage', collection: 'stages', parent: { level: 'template', field: 'template' }, label: 'name' },
  { key: 'task', collection: 'tasks', parent: { level: 'stage', field: 'stage' }, label: 'title' },
];

const list = (...nodes: string[]) => ({ nodes, more: false, loading: false });

const data: TreeData = {
  nodes: new Map(),
  children: new Map([
    [ROOT, list('template/t1', 'template/t2')],
    ['template/t1', list('stage/s1', 'stage/s2')],
    ['template/t2', list('stage/s3')],
    ['stage/s1', list('task/k1')],
    ['stage/s2', list('task/k2')],
  ]),
  counts: new Map(),
};

describe('change invalidates only the affected parents', () => {
  it('a move refetches the old parent and the new one, nothing else', () => {
    expect(
      affectedLists(levels, data, {
        collection: 'tasks',
        recordId: 'k1',
        op: 'UPDATED',
        lookups: { stage: 's2' },
      }).sort(),
    ).toEqual(['stage/s1', 'stage/s2']);
  });

  it('a new parent that is not loaded is not read', () => {
    expect(
      affectedLists(levels, data, { collection: 'tasks', recordId: 'k1', op: 'UPDATED', lookups: { stage: 's9' } }),
    ).toEqual(['stage/s1']);
  });

  it('a change without the lookup refetches only the loaded lists of that collection', () => {
    expect(affectedLists(levels, data, { collection: 'stages', recordId: 's7', op: 'CREATED' }).sort()).toEqual([
      'template/t1',
      'template/t2',
    ]);
    expect(affectedLists(levels, data, { collection: 'tasks', recordId: 'k5', op: 'DELETED' }).sort()).toEqual([
      'stage/s1',
      'stage/s2',
    ]);
  });

  it('a root level change reads the root list; another collection reads nothing', () => {
    expect(
      affectedLists(levels, data, { collection: 'templates', recordId: 't3', op: 'CREATED', lookups: {} }),
    ).toEqual([ROOT]);
    expect(affectedLists(levels, data, { collection: 'users', recordId: 'u1', op: 'UPDATED' })).toEqual([]);
  });

  it('a recursive level: the old parent and the new parent node, or the root when emptied', () => {
    const recursive: TreeLevel[] = [
      { key: 'agreement', collection: 'agreements', recursive: 'parentAgreement', label: 'name' },
    ];
    const tree: TreeData = {
      nodes: new Map(),
      children: new Map([
        [ROOT, list('agreement/a')],
        ['agreement/a', list('agreement/b')],
        ['agreement/c', list()],
      ]),
      counts: new Map(),
    };
    const moved = (value: string | null) =>
      affectedLists(recursive, tree, {
        collection: 'agreements',
        recordId: 'b',
        op: 'UPDATED',
        lookups: { parentAgreement: value },
      }).sort();
    expect(moved('c')).toEqual(['agreement/a', 'agreement/c']);
    expect(moved(null)).toEqual(['', 'agreement/a']);
  });
});
