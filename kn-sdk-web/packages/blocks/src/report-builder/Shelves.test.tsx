/** The shelves by key, by menu and by pointer (kn-dev spec p11/04 R11, R35). */
import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { START } from '../testing/reportBuilder.ts';
import { renderPart } from '../testing/reportScreen.tsx';
import { carry, inHand } from './dragging.ts';
import { Shelves } from './Shelves.tsx';
import type { BuilderStore } from './store.ts';
import type { Groups, Report } from './types.ts';

const TWO: Report = {
  ...START,
  datasets: [
    {
      ...START.datasets[0],
      rows: [
        { key: 'region', field: 'region' },
        { key: 'paid', field: 'paid' },
      ],
    },
  ],
} as unknown as Report;

const shelf = (name: string): HTMLElement => screen.getByTestId(`kn-report-builder-shelf-${name}`);
const chips = (name: string): HTMLElement[] => within(shelf(name)).queryAllByTestId('kn-report-builder-chip');
const keys = (store: BuilderStore, name: 'rows' | 'columns'): string[] =>
  ((store.dataset as Groups)[name] ?? []).map(({ key }) => key);

/** jsdom has no data transfer: the builder keeps what is carried itself. */
const transfer = { dataTransfer: { setData: () => undefined, effectAllowed: 'none' } };

describe('the shelves', () => {
  it('keyboard: one stop per shelf, arrows walk, Alt and an arrow move, Delete removes', async () => {
    const { store } = await renderPart(<Shelves />, TWO);
    const user = userEvent.setup();
    expect(chips('rows').map(({ tabIndex }) => tabIndex)).toEqual([0, -1]);
    chips('rows')[0]?.focus();
    await user.keyboard('{ArrowRight}');
    expect(chips('rows')[1]).toHaveFocus();
    await user.keyboard('{Alt>}{ArrowLeft}{/Alt}');
    expect(keys(store, 'rows')).toEqual(['paid', 'region']);
    expect(chips('rows')[0]).toHaveFocus();
    expect(store.state.said.text).toBe('Paid moved to Rows, place 1');
    await user.keyboard('{Delete}');
    expect(keys(store, 'rows')).toEqual(['region']);
    expect(chips('rows')[0]).toHaveFocus();
    expect(store.state.said.text).toBe('Paid removed');
    await user.keyboard('{Delete}');
    await waitFor(() => expect(document.activeElement).toHaveTextContent('Rows'));
  });

  it('a chip is a button that opens its settings, and its menu does what a drag does', async () => {
    const { store } = await renderPart(<Shelves />, TWO);
    const user = userEvent.setup();
    await user.click(chips('rows')[0] as HTMLElement);
    expect(store.state.selected).toEqual({ kind: 'chip', place: { shelf: 'rows', index: 0 } });
    expect(chips('rows')[0]).toHaveAttribute('aria-pressed', 'true');
    await user.click(within(shelf('rows')).getByRole('button', { name: 'Actions of Region' }));
    await user.click(await screen.findByRole('menuitem', { name: 'Move to Columns' }));
    expect(keys(store, 'columns')).toEqual(['placedAt', 'region']);
  });

  it('a field and a chip land where they are dropped', async () => {
    const { store } = await renderPart(<Shelves />, TWO);
    fireEvent.dragStart(chips('rows')[0] as HTMLElement, transfer);
    expect(inHand()).toMatchObject({ kind: 'chip' });
    fireEvent.dragOver(shelf('columns'));
    fireEvent.drop(shelf('columns'));
    expect(keys(store, 'columns')).toContain('region');
    expect(inHand()).toBeNull();
  });

  it('say why something cannot stand there, and change nothing', async () => {
    const { store } = await renderPart(<Shelves />, TWO);
    const before = store.report;
    const amount = store.fields().find(({ path }) => path === 'amount');
    carry({ kind: 'source', source: { kind: 'field', field: amount as never } });
    fireEvent.drop(shelf('rows'));
    expect(store.report).toBe(before);
    expect(store.state.notice?.text).toBe('blocks.reportBuilder.refused.notKey');
  });
});
