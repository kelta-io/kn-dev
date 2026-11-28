// Kn-dev spec ops/ui-portability R20: a section's collapse state is the user's own
// `ui.layout.collapsed` value (`<view>/<node>` → boolean), which keeps the newest 500 entries.
import { screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { collapsedOf, LAYOUT_COLLAPSED, MAX_COLLAPSED, withCollapsed } from './prefs.ts';
import { RecordSection } from './RecordSection.tsx';
import { sampleServer } from './testing/harness.tsx';
import { renderBlock } from './testing/render.tsx';

const many = (count: number): Record<string, boolean> =>
  Object.fromEntries(Array.from({ length: count }, (_, index) => [`view/node-${index}`, index % 2 === 0]));

describe('RecordSection', () => {
  it('keeps the newest 500', async () => {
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

    // The block writes through it: a stored value of 500 entries stays at 500.
    const user = userEvent.setup();
    const server = sampleServer({
      ownSettings: [
        {
          type: 'setting-values',
          id: 'own-1',
          attributes: { key: LAYOUT_COLLAPSED, value: many(MAX_COLLAPSED) },
          links: { self: '/api/me/setting-values/own-1' },
        },
      ],
    });
    renderBlock(
      <RecordSection title="Main" prefKey="core.page/main">
        <p>child</p>
      </RecordSection>,
      { server },
    );
    await user.click(screen.getByRole('button', { name: 'Collapse Main' }));
    await waitFor(() =>
      expect(
        (server.ownSettings()[0]?.attributes.value as Record<string, boolean> | undefined)?.['core.page/main'],
      ).toBe(true),
    );
    const stored = server.ownSettings()[0]?.attributes.value as Record<string, boolean>;
    expect(Object.keys(stored)).toHaveLength(MAX_COLLAPSED);
    expect(Object.keys(stored).at(-1)).toBe('core.page/main');
  });
});
