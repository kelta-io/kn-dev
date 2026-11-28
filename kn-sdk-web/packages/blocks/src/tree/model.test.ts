/**
 * kn-protocol's tree fixtures (`ui/conformance/tree/*.json`, kn-dev spec p2/42 C10) against the
 * pure row model, so the native renderers and this one draw the same rows.
 */
import { describe, expect, it } from 'vitest';
import checkbox from './conformance/checkbox.json' with { type: 'json' };
import keyboard from './conformance/keyboard.json' with { type: 'json' };
import rows from './conformance/rows.json' with { type: 'json' };
import {
  type ChildList,
  checkState,
  keyEffect,
  pathOf,
  rowWindow,
  searchData,
  type TreeData,
  type TreeNode,
  type TreeRow,
  toggleCheck,
  typeAhead,
  visibleRows,
} from './model.ts';

interface FixtureData {
  readonly nodes: readonly TreeNode[];
  readonly children: Readonly<Record<string, ChildList>>;
  readonly counts: Readonly<Record<string, number>>;
}

function dataOf(fixture: FixtureData): TreeData {
  return {
    nodes: new Map(fixture.nodes.map((node) => [node.key, node])),
    children: new Map(Object.entries(fixture.children)),
    counts: new Map(Object.entries(fixture.counts)),
  };
}

function compact(row: TreeRow): Record<string, unknown> {
  if (row.kind !== 'node') {
    return { kind: row.kind, key: row.key, depth: row.depth };
  }
  const { kind, key, depth, expanded, hasChildren, setsize, posinset } = row;
  return { kind, key, depth, expanded, hasChildren, setsize, posinset };
}

describe('tree rows (kn-protocol ui/conformance/tree/rows.json)', () => {
  const data = dataOf(rows.data as FixtureData);
  for (const each of rows.cases) {
    it(each.name, () => {
      const hidden = 'hidden' in each ? new Set(each.hidden as string[]) : undefined;
      expect(visibleRows(data, new Set(each.expanded), { hidden }).map(compact)).toEqual(each.expect);
    });
  }

  it(rows.cycle.description, () => {
    const cyclic = dataOf(rows.cycle.data as FixtureData);
    expect(visibleRows(cyclic, new Set(rows.cycle.expanded)).map(compact)).toEqual(rows.cycle.expect);
  });

  it('a path is root first', () => {
    expect(pathOf(data, 'task/k1')).toEqual(['template/t1', 'stage/s1']);
    expect(pathOf(data, 'template/t1')).toEqual([]);
  });
});

describe('checkbox partial (kn-protocol ui/conformance/tree/checkbox.json)', () => {
  const data = dataOf(checkbox.data as FixtureData);
  for (const each of checkbox.cases) {
    it(each.name, () => {
      let checked: ReadonlySet<string> = new Set();
      let partial = false;
      for (const key of each.toggle) {
        ({ checked, partial } = toggleCheck(data, checked, key));
      }
      expect([...checked].sort()).toEqual([...each.checked].sort());
      expect(partial).toBe(each.partial);
      for (const [key, state] of Object.entries(each.state)) {
        expect(checkState(data, checked, key), key).toBe(state);
      }
    });
  }
});

describe('keys, type-ahead and the window (kn-protocol ui/conformance/tree/keyboard.json)', () => {
  const list = keyboard.rows.map(
    (row, index): TreeRow => ({
      kind: 'node',
      key: row.key,
      parent: row.parent,
      node: {
        key: row.key,
        level: row.key.split('/')[0] ?? '',
        id: String(index),
        label: row.label,
        leaf: !row.hasChildren,
      },
      depth: row.parent === '' ? 1 : 2,
      expanded: row.expanded,
      hasChildren: row.hasChildren,
      loading: false,
      setsize: 1,
      posinset: 1,
    }),
  );
  for (const each of keyboard.cases) {
    it(`${each.key} from row ${each.from}`, () => {
      expect(keyEffect(list, each.from, each.key)).toEqual(each.effect);
    });
  }
  for (const each of keyboard.typeAhead) {
    it(`type-ahead "${each.text}" from row ${each.from}`, () => {
      expect(typeAhead(list, each.from, each.text)).toBe(each.index);
    });
  }
  for (const each of keyboard.window) {
    it(`window of ${each.count} rows at ${each.scrollTop}`, () => {
      expect(rowWindow(each.count, each.scrollTop, each.viewport, each.rowHeight, each.overscan)).toEqual({
        start: each.start,
        end: each.end,
      });
    });
  }
});

describe('search results', () => {
  it('merges hits under their paths, ancestors expanded and sorted by label', () => {
    const node = (level: string, id: string, label: string): TreeNode => ({
      key: `${level}/${id}`,
      level,
      id,
      label,
      leaf: level === 'task',
    });
    const t1 = node('template', 't1', 'Alpha');
    const s1 = node('stage', 's1', 'Design');
    const { data, expanded } = searchData([
      { node: node('task', 'k2', 'Zeta'), path: [t1, s1] },
      { node: node('task', 'k1', 'Sketch'), path: [t1, s1] },
      { node: node('template', 't9', 'Omega'), path: [] },
    ]);
    expect([...expanded].sort()).toEqual(['stage/s1', 'template/t1']);
    expect(visibleRows(data, expanded).map((row) => row.key)).toEqual([
      'template/t1',
      'stage/s1',
      'task/k1',
      'task/k2',
      'template/t9',
    ]);
    expect(visibleRows(data, expanded).find((row) => row.key === 'template/t9')).toMatchObject({ hasChildren: false });
  });
});
