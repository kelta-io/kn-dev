import type { RenderModelRecordDetailRelatedList } from '@kn/protocol';
import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { useState } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { RelatedListView } from './RelatedList.tsx';
import { renderBlock } from './testing/render.tsx';

type Ready = Extract<RenderModelRecordDetailRelatedList, { status: 'ready' }>;

const link = (id: string) => ({ route: 'records.detail', params: { collection: 'quote-lines', id } });
const text = (value: string) => ({ text: value });
const control = (field: string, value: string) => ({
  field,
  label: field,
  renderer: 'text',
  value,
  error: null,
  required: false,
  help: null,
  disabled: false,
});

/** The core's model of an editable, ordered grid (kn-dev spec p8/15 R22), as the fixtures record it. */
function grid(overrides: Partial<Ready> = {}): Ready {
  return {
    status: 'ready',
    title: 'Quote lines',
    columns: [
      { field: 'name', label: 'Name', editable: true },
      { field: 'quantity', label: 'Quantity', editable: true },
    ],
    rows: [
      {
        key: 'l1',
        link: link('l1'),
        cells: [text('Widget A'), text('2')],
        actions: { moveDown: { label: 'Move down' } },
      },
      {
        key: 'l2',
        link: link('l2'),
        cells: [text('Widget B'), text('1')],
        actions: { moveUp: { label: 'Move up' }, delete: { label: 'Delete' } },
      },
    ],
    add: { label: 'Add', under: false },
    reorder: { available: true },
    labels: { save: 'Save', cancel: 'Cancel' },
    ...overrides,
  };
}

let setModel: (model: Ready) => void = () => {};

/** The view over a model the test can replace, as the core's patches do. */
function Host({
  initial,
  dispatch,
}: {
  readonly initial: Ready;
  readonly dispatch: (name: string, payload?: unknown) => void;
}) {
  const [model, set] = useState(initial);
  setModel = set;
  return <RelatedListView model={model} onPage={() => {}} onRetry={() => {}} dispatch={dispatch} />;
}

function draw(model: Ready) {
  const dispatch = vi.fn();
  renderBlock(<Host initial={model} dispatch={dispatch} />);
  return { dispatch };
}

describe('RelatedList', () => {
  it('grid keyboard: open, move, cancel, save on leave', () => {
    const { dispatch } = draw(grid());
    const table = screen.getByRole('grid', { name: 'Quote lines' });
    const first = within(table).getByTestId('related-cell-0-name');
    expect(first.getAttribute('tabindex')).toBe('0');
    // Arrows move between cells; only the active one is in the tab order.
    first.focus();
    fireEvent.keyDown(first, { key: 'ArrowRight' });
    const quantity = within(table).getByTestId('related-cell-0-quantity');
    expect(document.activeElement).toBe(quantity);
    expect(first.getAttribute('tabindex')).toBe('-1');
    fireEvent.keyDown(quantity, { key: 'ArrowDown' });
    expect(document.activeElement).toBe(within(table).getByTestId('related-cell-1-quantity'));
    // Enter or F2 opens the cell.
    fireEvent.keyDown(document.activeElement as Element, { key: 'Enter' });
    expect(dispatch).toHaveBeenLastCalledWith('editCell', { key: 'l2', field: 'quantity' });
    fireEvent.keyDown(document.activeElement as Element, { key: 'F2' });
    expect(dispatch).toHaveBeenLastCalledWith('editCell', { key: 'l2', field: 'quantity' });

    // The core opened the row: its cells are the form's controls, the opened one focused.
    const open = grid();
    open.rows = [
      open.rows[0] as Ready['rows'][number],
      {
        ...(open.rows[1] as Ready['rows'][number]),
        editing: {
          cells: { name: control('name', 'Widget B'), quantity: control('quantity', '1') },
          field: 'quantity',
          errors: ['A final line cannot change.'],
          notices: [],
          busy: false,
        },
      },
    ];
    act(() => setModel(open));
    const input = screen.getByTestId('field-quantity');
    expect(document.activeElement).toBe(input);
    // A change is the row's cellChange.
    fireEvent.change(input, { target: { value: '3' } });
    expect(dispatch).toHaveBeenLastCalledWith('cellChange', { key: 'l2', field: 'quantity', value: '3' });
    // The row's error is announced.
    const notes = screen.getByTestId('related-row-error-1');
    expect(notes.querySelector('[aria-live="polite"]')?.textContent).toContain('A final line cannot change.');
    // Enter on the last editable cell saves.
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(dispatch).toHaveBeenLastCalledWith('saveRow', { key: 'l2' });
    // Escape leaves the control for its cell; a second Escape cancels the row.
    fireEvent.keyDown(input, { key: 'Escape' });
    const cell = within(screen.getByRole('grid')).getByTestId('related-cell-1-quantity');
    expect(document.activeElement).toBe(cell);
    fireEvent.keyDown(cell, { key: 'Escape' });
    expect(dispatch).toHaveBeenLastCalledWith('cancelRow', { key: 'l2' });
    // Leaving the open row for another row of the grid saves it.
    dispatch.mockClear();
    const other = within(screen.getByRole('grid')).getByTestId('related-cell-0-name');
    fireEvent.blur(screen.getByTestId('field-name'), { relatedTarget: other });
    expect(dispatch).toHaveBeenCalledWith('saveRow', { key: 'l2' });
    // Add is the model's.
    fireEvent.click(screen.getByTestId('related-add'));
    expect(dispatch).toHaveBeenLastCalledWith('addRow', {});
  });

  it('treegrid levels', async () => {
    const { dispatch } = draw(
      grid({
        add: { label: 'Add', under: true },
        rows: [
          {
            key: 'a',
            link: link('a'),
            cells: [text('Design'), text('1')],
            depth: 0,
            actions: { addUnder: { label: 'Add under this row' } },
          },
          { key: 'a1', link: link('a1'), cells: [text('Sketch'), text('1')], depth: 1, parent: 'a' },
          { key: 'a2', link: link('a2'), cells: [text('Review'), text('1')], depth: 1, parent: 'a' },
          { key: 'b', link: link('b'), cells: [text('Build'), text('1')], depth: 0 },
        ],
        totals: { cells: [null, text('4')], count: text('4 rows'), status: 'ready' },
      }),
    );
    const table = screen.getByRole('treegrid', { name: 'Quote lines' });
    const rows = within(table)
      .getAllByRole('row')
      .filter((row) => row.getAttribute('aria-level') !== null);
    expect(
      rows.map((row) => [
        row.getAttribute('aria-level'),
        row.getAttribute('aria-posinset'),
        row.getAttribute('aria-setsize'),
      ]),
    ).toEqual([
      ['1', '1', '2'],
      ['2', '1', '2'],
      ['2', '2', '2'],
      ['1', '2', '2'],
    ]);
    expect(rows[0]?.getAttribute('aria-expanded')).toBe('true');
    expect(rows[3]?.hasAttribute('aria-expanded')).toBe(false);
    // ArrowLeft on a parent's first cell collapses it; ArrowRight expands it again.
    const first = within(table).getByTestId('related-cell-0-name');
    first.focus();
    fireEvent.keyDown(first, { key: 'ArrowLeft' });
    expect(within(table).queryByTestId('related-row-1')?.getAttribute('data-row-key')).toBe('b');
    fireEvent.keyDown(within(table).getByTestId('related-cell-0-name'), { key: 'ArrowRight' });
    expect(within(table).getByTestId('related-row-1').getAttribute('data-row-key')).toBe('a1');
    // The totals are a tfoot row, the count in the first cell.
    const totals = screen.getByTestId('related-totals');
    expect(totals.closest('tfoot')).not.toBeNull();
    expect(totals.textContent).toContain('4 rows');
    // The row menu's add under is the model's action.
    fireEvent.pointerDown(screen.getByTestId('related-row-menu-0'), { button: 0, ctrlKey: false });
    fireEvent.click(screen.getByText('Add under this row'));
    // It runs once the menu has closed: the row it opens takes focus, not the menu's button.
    await waitFor(() => expect(dispatch).toHaveBeenLastCalledWith('addRow', { under: 'a' }));
    expect(document.activeElement).not.toBe(screen.getByTestId('related-row-menu-0'));
  });

  it('a plain list stays a table, with no grid', () => {
    renderBlock(
      <RelatedListView
        model={{
          status: 'ready',
          title: 'Tasks',
          columns: [{ field: 'title', label: 'Title' }],
          rows: [{ key: 't1', link: null, cells: [text('Plan')] }],
        }}
        onPage={() => {}}
        onRetry={() => {}}
        dispatch={() => {}}
      />,
    );
    expect(screen.queryByRole('grid')).toBeNull();
    expect(screen.getByTestId('related-row-0').textContent).toContain('Plan');
  });
});
