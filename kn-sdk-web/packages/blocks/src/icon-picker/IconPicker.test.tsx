/**
 * `kn.icon-picker` (kn-dev spec p8/14 R13): search by name, alias and tag; the grid's roving focus;
 * the recent picks kept in the own setting `ui.icons.recent`.
 */
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { createFakeServer } from '../testing/fakeServer.ts';
import { resource } from '../testing/fixtures.ts';
import { renderBlock } from '../testing/render.tsx';
import { gridIndex } from './grid.ts';
import { IconPicker } from './IconPicker.tsx';
import { type IconSet, iconMatches, recentOf, withRecent } from './search.ts';

function Harness({
  initial = null,
  onValue = () => {},
}: {
  readonly initial?: string | null;
  readonly onValue?: (value: string | null) => void;
}): ReactNode {
  const [value, setValue] = useState(initial);
  return (
    <IconPicker
      value={value}
      onChange={(next) => {
        setValue(next);
        onValue(next);
      }}
    />
  );
}

/** The labels of the grid's cells, in order. */
function cells(): string[] {
  return within(screen.getByTestId('kn-icon-picker-grid'))
    .getAllByRole('button')
    .map((cell) => cell.getAttribute('aria-label') ?? '');
}

async function openPicker(user: ReturnType<typeof userEvent.setup>): Promise<void> {
  await user.click(screen.getByTestId('kn-icon-picker-trigger'));
  await screen.findByTestId('kn-icon-picker-grid');
}

const SET: IconSet = {
  icons: [
    { name: 'circle-alert', tags: ['warning'] },
    { name: 'house', tags: ['home', 'living'] },
    { name: 'sailboat', tags: ['ship', 'harbor'] },
    { name: 'ship', tags: ['boat'] },
  ],
  aliases: { 'alert-circle': 'circle-alert', home: 'house' },
  flags: ['de', 'fr'],
};

describe('kn.icon-picker', () => {
  it('searches tags and aliases', async () => {
    const country = (code: string) => ({ de: 'Germany', fr: 'France' })[code] ?? code;
    // A name first, then an alias, then a tag; a pick writes the icon's own name.
    expect(iconMatches(SET, 'icons', 'ship', country).map((item) => item.value)).toEqual(['ship', 'sailboat']);
    expect(iconMatches(SET, 'icons', 'alert-circle', country).map((item) => item.value)).toEqual(['circle-alert']);
    expect(iconMatches(SET, 'icons', 'HARBOR', country).map((item) => item.value)).toEqual(['sailboat']);
    expect(iconMatches(SET, 'flags', 'germ', country)).toEqual([{ value: 'flag:de', label: 'Germany (DE)' }]);
    expect(iconMatches(SET, 'flags', 'fr', country).map((item) => item.value)).toEqual(['flag:fr']);

    // The same through the control, over the real set.
    const user = userEvent.setup();
    const onValue = vi.fn();
    renderBlock(<Harness onValue={onValue} />, { server: createFakeServer({ fieldTypes: [], collections: [] }) });
    await openPicker(user);
    await user.type(screen.getByTestId('kn-icon-picker-search'), 'alert-circle');
    await waitFor(() => expect(cells()[0]).toBe('circle-alert'));
    await user.clear(screen.getByTestId('kn-icon-picker-search'));
    await user.type(screen.getByTestId('kn-icon-picker-search'), 'harbour');
    await waitFor(() => expect(cells()).toContain('sailboat'));
    await user.click(screen.getByRole('button', { name: 'sailboat' }));
    expect(onValue).toHaveBeenLastCalledWith('sailboat');
    // The chosen value shows on the trigger, with a Clear button.
    expect(screen.getByTestId('kn-icon-picker-trigger')).toHaveTextContent('sailboat');
    await user.click(screen.getByTestId('kn-icon-picker-clear'));
    expect(onValue).toHaveBeenLastCalledWith(null);
    expect(screen.queryByTestId('kn-icon-picker-clear')).toBeNull();
  });

  it('flags show each country by name', async () => {
    const user = userEvent.setup();
    const onValue = vi.fn();
    renderBlock(<Harness onValue={onValue} />, { server: createFakeServer({ fieldTypes: [], collections: [] }) });
    await openPicker(user);
    await user.click(screen.getByTestId('kn-icon-picker-tab-flags'));
    await user.type(screen.getByTestId('kn-icon-picker-search'), 'germany');
    const germany = await screen.findByRole('button', { name: 'Germany (DE)' });
    expect(germany.querySelector('img')).toHaveAttribute('src', '/ui/shell/flags/de.svg');
    await user.click(germany);
    expect(onValue).toHaveBeenLastCalledWith('flag:de');
  });

  it('grid keys move focus', async () => {
    expect(gridIndex('ArrowRight', 0, 20, 8)).toBe(1);
    expect(gridIndex('ArrowLeft', 0, 20, 8)).toBe(0);
    expect(gridIndex('ArrowDown', 3, 20, 8)).toBe(11);
    expect(gridIndex('ArrowDown', 13, 20, 8)).toBe(13);
    expect(gridIndex('ArrowUp', 11, 20, 8)).toBe(3);
    expect(gridIndex('Home', 11, 20, 8)).toBe(8);
    expect(gridIndex('End', 9, 20, 8)).toBe(15);
    expect(gridIndex('End', 17, 20, 8)).toBe(19);
    expect(gridIndex('Home', 17, 20, 8, true)).toBe(0);
    expect(gridIndex('End', 2, 20, 8, true)).toBe(19);
    expect(gridIndex('a', 2, 20, 8)).toBeNull();

    const user = userEvent.setup();
    renderBlock(<Harness />, { server: createFakeServer({ fieldTypes: [], collections: [] }) });
    await openPicker(user);
    const grid = screen.getByTestId('kn-icon-picker-grid');
    expect(grid).toHaveAttribute('role', 'grid');
    const buttons = within(grid).getAllByRole('button');
    // One tab stop: the first cell.
    expect(buttons.filter((button) => button.tabIndex === 0)).toEqual([buttons[0]]);
    buttons[0]?.focus();
    await user.keyboard('{ArrowRight}');
    expect(buttons[1]).toHaveFocus();
    await user.keyboard('{ArrowDown}');
    expect(buttons[9]).toHaveFocus();
    expect(buttons[9]).toHaveAttribute('tabindex', '0');
    expect(buttons[1]).toHaveAttribute('tabindex', '-1');
    await user.keyboard('{End}');
    expect(buttons[15]).toHaveFocus();
    await user.keyboard('{Home}');
    expect(buttons[8]).toHaveFocus();
    await user.keyboard('{ArrowUp}');
    expect(buttons[0]).toHaveFocus();
  });

  it('recent picks are an own setting', async () => {
    expect(withRecent(['a', 'b'], 'b')).toEqual(['b', 'a']);
    expect(
      withRecent(
        Array.from({ length: 12 }, (_, index) => `n${index}`),
        'x',
      ),
    ).toHaveLength(12);
    expect(recentOf(['a', 3, '', 'b'])).toEqual(['a', 'b']);
    expect(recentOf({ a: 1 })).toEqual([]);

    const user = userEvent.setup();
    const server = createFakeServer({
      fieldTypes: [],
      collections: [],
      ownSettings: [resource('setting-values', 'own-1', { key: 'ui.icons.recent', value: ['house', 'flag:fr'] })],
    });
    renderBlock(<Harness />, { server, settings: { 'ui.icons.recent': ['house', 'flag:fr'] } });
    await openPicker(user);
    // The recent row comes from the user's setting.
    const recent = screen.getByTestId('kn-icon-picker-recent');
    expect(
      within(recent)
        .getAllByRole('button')
        .map((cell) => cell.getAttribute('aria-label')),
    ).toEqual(['house', 'flag:fr']);
    await user.type(screen.getByTestId('kn-icon-picker-search'), 'sailboat');
    await user.click(await screen.findByRole('button', { name: 'sailboat' }));
    // Newest first, through /api/me/setting-values: never browser storage.
    await waitFor(() =>
      expect(server.ownSettings()[0]?.attributes).toEqual({
        key: 'ui.icons.recent',
        value: ['sailboat', 'house', 'flag:fr'],
      }),
    );
    expect(
      server.requests.some((request) => request.method === 'PATCH' && request.path === '/api/me/setting-values/own-1'),
    ).toBe(true);
    // The picker shows the pick first next time, before the write is read back.
    await openPicker(user);
    expect(
      within(screen.getByTestId('kn-icon-picker-recent'))
        .getAllByRole('button')
        .map((cell) => cell.getAttribute('aria-label')),
    ).toEqual(['sailboat', 'house', 'flag:fr']);
  });
});
