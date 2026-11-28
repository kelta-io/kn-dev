import type { TreeLevel } from '@kn/blocks';
import { describe, expect, it } from 'vitest';
import type { RouteTarget } from '../router/targets.ts';
import { hierarchyMode, homeHierarchy, scopeFilter, treeFor } from './hierarchyMode.ts';

const list = (params: Record<string, unknown>): RouteTarget => ({ kind: 'component', ref: 'kn.record-list', params });

const LEVELS: TreeLevel[] = [
  { key: 'folder', collection: 'folders', recursive: 'parentFolder', label: 'name' },
  { key: 'document', collection: 'documents', parent: { level: 'folder', field: 'folder' }, label: 'title' },
];
const ROWS = [
  { name: 'other', displayName: 'Other', levels: [{ key: 'a', collection: 'accounts', label: 'name' }] },
  { name: 'library', displayName: 'Library', levels: LEVELS },
];

describe('hierarchyMode', () => {
  it('reads the prop, never the pinned view', () => {
    expect(hierarchyMode({ hierarchy: 'tree' })).toBe('tree');
    expect(hierarchyMode({ hierarchy: 'scoped', view: 'open-cases' })).toBe('scoped');
    expect(hierarchyMode({ view: 'customer-directory-tree' })).toBeNull();
    expect(hierarchyMode({ hierarchy: 'other' })).toBeNull();
    expect(hierarchyMode({})).toBeNull();
  });
});

describe('deprecated prop maps to the tree block (kn-dev spec p2/42 C5)', () => {
  it('the home tree names its ui-hierarchies row, or the one rooted at its collection', () => {
    const home = homeHierarchy(list({ hierarchy: 'tree', collection: 'folders', title: 'Files' }));
    expect(home).toEqual({ collection: 'folders', tree: null, title: 'Files' });
    expect(home && treeFor(ROWS, home)?.name).toBe('library');
    const named = homeHierarchy(list({ hierarchy: 'tree', collection: 'folders', tree: 'other' }));
    expect(named && treeFor(ROWS, named)?.name).toBe('other');
    expect(treeFor(ROWS, { collection: 'nothing', tree: null, title: null })).toBeNull();
  });

  it('is null for any other home', () => {
    expect(homeHierarchy(list({ hierarchy: 'scoped', collection: 'folders' }))).toBeNull();
    expect(homeHierarchy(list({ hierarchy: 'tree', collection: { $route: 'collection' } }))).toBeNull();
    expect(homeHierarchy(list({ view: 'customer-directory-tree', collection: 'folders' }))).toBeNull();
    expect(
      homeHierarchy({ kind: 'component', ref: 'shell.app-home', params: { hierarchy: 'tree', collection: 'x' } }),
    ).toBeNull();
    expect(homeHierarchy({ kind: 'redirect', ref: 'core.app.records' })).toBeNull();
  });

  it('a scoped list filters by the tie to the selected level, or descendantOf on a recursive one (R9)', () => {
    expect(scopeFilter(LEVELS, 'documents', { level: 'folder', id: 'f2' })).toEqual({
      field: 'folder',
      op: 'eq',
      value: 'f2',
    });
    expect(scopeFilter(LEVELS, 'folders', { level: 'folder', id: 'f2' })).toEqual({
      field: 'parentFolder',
      op: 'descendantOf',
      value: 'f2',
    });
    expect(scopeFilter(LEVELS, 'documents', { level: 'document', id: 'd1' })).toBeNull();
    expect(scopeFilter(LEVELS, 'people', { level: 'folder', id: 'f2' })).toBeNull();
    expect(scopeFilter(LEVELS, 'documents', null)).toBeNull();
  });
});
