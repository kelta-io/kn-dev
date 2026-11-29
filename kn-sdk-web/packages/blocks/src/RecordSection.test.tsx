// Kn-dev spec ops/ui-portability R20: a section's collapse state is the user's own
// `ui.layout.collapsed` value (`<view>/<node>` → boolean), which keeps the newest 500 entries.
// In a view the core keeps it; these are the value's own rules.
import { describe, expect, it } from 'vitest';
import { collapsedOf, MAX_COLLAPSED, withCollapsed } from './prefs.ts';

const many = (count: number): Record<string, boolean> =>
  Object.fromEntries(Array.from({ length: count }, (_, index) => [`view/node-${index}`, index % 2 === 0]));

describe('RecordSection', () => {
  it('keeps the newest 500', () => {
    const full = withCollapsed(many(MAX_COLLAPSED), 'view/new', true);
    expect(Object.keys(full)).toHaveLength(MAX_COLLAPSED);
    // The oldest went; the newest is last.
    expect(full['view/node-0']).toBeUndefined();
    expect(Object.keys(full).at(-1)).toBe('view/new');
    // A changed entry moves last, without growing the value.
    const again = withCollapsed(full, 'view/node-1', true);
    expect(Object.keys(again)).toHaveLength(MAX_COLLAPSED);
    expect(Object.keys(again).at(-1)).toBe('view/node-1');
    // Only booleans are read back.
    expect(collapsedOf({ a: true, b: 'yes', c: false })).toEqual({ a: true, c: false });
    expect(collapsedOf([true])).toEqual({});
  });
});
