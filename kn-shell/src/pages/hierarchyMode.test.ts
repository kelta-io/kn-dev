import { describe, expect, it } from 'vitest';
import type { RouteTarget } from '../router/targets.ts';
import { hierarchyMode, homeHierarchy } from './hierarchyMode.ts';

const list = (params: Record<string, unknown>): RouteTarget => ({ kind: 'component', ref: 'kn.record-list', params });

describe('hierarchyMode', () => {
  it('reads the prop, never the pinned view', () => {
    expect(hierarchyMode({ hierarchy: 'tree' })).toBe('tree');
    expect(hierarchyMode({ hierarchy: 'scoped', view: 'open-cases' })).toBe('scoped');
    expect(hierarchyMode({ view: 'customer-directory-tree' })).toBeNull();
    expect(hierarchyMode({ view: 'hierarchy-scoped' })).toBeNull();
    expect(hierarchyMode({ hierarchy: 'other' })).toBeNull();
    expect(hierarchyMode({})).toBeNull();
  });
});

describe('homeHierarchy', () => {
  it('frames the app when the home is a tree with a collection', () => {
    expect(homeHierarchy(list({ hierarchy: 'tree', collection: 'directory', title: 'Accounts' }))).toEqual({
      collection: 'directory',
      title: 'Accounts',
    });
    expect(homeHierarchy(list({ hierarchy: 'tree', collection: 'directory' }))?.title).toBe('Hierarchy');
  });

  it('is null for any other home', () => {
    expect(homeHierarchy(list({ hierarchy: 'scoped', collection: 'directory' }))).toBeNull();
    expect(homeHierarchy(list({ hierarchy: 'tree', collection: { $route: 'collection' } }))).toBeNull();
    expect(homeHierarchy(list({ view: 'customer-directory-tree', collection: 'directory' }))).toBeNull();
    expect(
      homeHierarchy({ kind: 'component', ref: 'shell.app-home', params: { hierarchy: 'tree', collection: 'x' } }),
    ).toBeNull();
    expect(homeHierarchy({ kind: 'redirect', ref: 'core.app.records' })).toBeNull();
  });
});
