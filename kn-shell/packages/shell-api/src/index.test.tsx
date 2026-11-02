import { render, renderHook } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import {
  Brand,
  byOrderThenName,
  mayOpen,
  useCollections,
  useIssuer,
  useLocalStorage,
  useMessages,
  useNavigation,
  usePermissions,
  useRouteTable,
  useWorkspace,
} from './index.tsx';

describe('@kn/shell-api', () => {
  it.each([
    ['useWorkspace', () => useWorkspace()],
    ['usePermissions', () => usePermissions()],
    ['useRouteTable', () => useRouteTable()],
    ['useNavigation', () => useNavigation()],
    ['useIssuer', () => useIssuer()],
    ['useMessages', () => useMessages({})],
    ['useLocalStorage', () => useLocalStorage()],
    ['useCollections', () => useCollections('app')],
  ])('%s throws outside a ShellApiProvider', (name, hook) => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    expect(() => renderHook(hook)).toThrow(`${name}: no ShellApiProvider above this component`);
  });

  it('a chrome part throws outside a ShellApiProvider', () => {
    vi.spyOn(console, 'error').mockImplementation(() => undefined);
    expect(() => render(<Brand />)).toThrow('Brand: no ShellApiProvider above this component');
  });

  it('mayOpen is any-of, and an empty list is open', () => {
    expect(mayOpen({ permissions: [] }, {})).toBe(true);
    expect(mayOpen({ permissions: ['A', 'B'] }, { B: true })).toBe(true);
    expect(mayOpen({ permissions: ['A'] }, { A: false })).toBe(false);
  });

  it('byOrderThenName sorts by order, then name', () => {
    const rows = [
      { sortOrder: 2, name: 'a' },
      { sortOrder: 1, name: 'c' },
      { sortOrder: 1, name: 'b' },
    ];
    expect(rows.sort(byOrderThenName).map((row) => row.name)).toEqual(['b', 'c', 'a']);
  });
});
