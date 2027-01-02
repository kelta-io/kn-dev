// The grid tools (kn-dev spec p6/18 R23 → Test map).
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { describe, expect, it } from 'vitest';
import { renderBlock } from '../../testing.tsx';
import { EditorContext } from './editors.tsx';
import { GridInspector } from './GridInspector.tsx';
import {
  insertColumn,
  insertRow,
  mergeCells,
  placedCells,
  removeColumns,
  removeRows,
  setBorders,
  splitCells,
  wholeCells,
} from './grid.ts';
import { getAt, type Json, type JsonObject, newBlock, setAt } from './model.ts';
import { DOCUMENT_PROFILE } from './profiles.ts';

const words = (text: string): JsonObject => ({ type: 'paragraph', content: [{ type: 'text', text }] });
const cell = (text: string, extra: JsonObject = {}): JsonObject => ({ blocks: [words(text)], ...extra });
const area = (left: number, top: number, right: number, bottom: number) => ({ left, top, right, bottom });

/** a b c / d e f / g h i */
const nine: JsonObject = {
  type: 'grid',
  columns: [{ mm: 20 }, { fr: 1 }, { fr: 2 }],
  rows: [
    { cells: [cell('a'), cell('b'), cell('c')], height: { exact: 9 } },
    { cells: [cell('d'), cell('e'), cell('f')] },
    { cells: [cell('g'), cell('h'), cell('i')] },
  ],
};

/** Every place's words, `.` for an empty cell: spans repeat. */
const drawn = (grid: JsonObject): string[] => {
  const rows = (grid.rows as readonly Json[]).map(() => new Array<string>((grid.columns as Json[]).length).fill('!'));
  for (const place of placedCells(grid)) {
    const text = (place.cell.blocks as readonly JsonObject[])
      .map((block) => ((block.content as readonly JsonObject[])[0] as JsonObject).text)
      .join('');
    for (let y = place.y; y < place.y + place.down; y += 1) {
      rows[y]?.fill(text === '' ? '.' : text, place.x, place.x + place.across);
    }
  }
  return rows.map((row) => row.join(' '));
};

describe('grid rules', () => {
  it('merges to one cell with every block, and splits back', () => {
    const merged = mergeCells(nine, area(0, 0, 1, 1));
    expect(drawn(merged)).toEqual(['abde abde c', 'abde abde f', 'g h i']);
    expect(getAt(merged, ['rows', 0, 'cells', 0])).toMatchObject({ colSpan: 2, rowSpan: 2 });
    expect(getAt(merged, ['rows', 0, 'height'])).toEqual({ exact: 9 });
    expect(drawn(splitCells(merged, area(0, 0, 0, 0)))).toEqual(['abde . c', '. . f', 'g h i']);
  });

  it('keeps every cell whole when a selection cuts one', () => {
    const merged = mergeCells(nine, area(1, 1, 2, 2));
    expect(wholeCells(merged, area(0, 2, 1, 2))).toEqual(area(0, 1, 2, 2));
  });

  it('adds and removes rows and columns through a spanning cell', () => {
    const merged = mergeCells(nine, area(0, 0, 1, 1));
    expect(drawn(insertColumn(merged, 1))).toEqual(['abde abde abde c', 'abde abde abde f', 'g . h i']);
    expect(drawn(insertRow(merged, 1))).toEqual(['abde abde c', 'abde abde .', 'abde abde f', 'g h i']);
    expect(drawn(insertRow(merged, 3))).toEqual(['abde abde c', 'abde abde f', 'g h i', '. . .']);
    expect(drawn(removeColumns(merged, area(0, 0, 0, 0)))).toEqual(['abde c', 'abde f', 'h i']);
    expect(drawn(removeRows(merged, area(0, 0, 0, 0)))).toEqual(['abde abde f', 'g h i']);
    expect(drawn(removeRows(merged, area(0, 0, 0, 1)))).toEqual(['g h i']);
    expect(removeRows(merged, area(0, 0, 0, 2))).toBe(merged);
  });

  it('draws borders by preset, over a neighbour that names the same edge', () => {
    const line = { width: 1 };
    const sides = (grid: JsonObject) =>
      placedCells(grid).map((p) => Object.keys((p.cell.borders as JsonObject | undefined) ?? {}).join(' '));
    const outside = setBorders(nine, area(0, 0, 1, 1), 'outside', line);
    expect(sides(outside)).toEqual(['top left', 'top right', '', 'bottom left', 'right bottom', '', '', '', '']);
    expect(sides(setBorders(nine, area(1, 1, 1, 1), 'bottom', line))).toEqual([
      '',
      '',
      '',
      '',
      'bottom',
      '',
      '',
      '',
      '',
    ]);
    const all = setBorders(nine, area(0, 0, 2, 2), 'all', line);
    expect(new Set(sides(all))).toEqual(new Set(['top right bottom left']));
    // The cells around the middle named its edges too: `none` takes those lines away.
    const none = sides(setBorders(all, area(1, 1, 1, 1), 'none', line));
    expect([none[1], none[3], none[4], none[5], none[7]]).toEqual([
      'top right left',
      'top bottom left',
      '',
      'top right bottom',
      'right bottom left',
    ]);
  });
});

let current: JsonObject = nine;

function Harness({ props }: { readonly props: { readonly grid: JsonObject } }): ReactNode {
  const [item, setItem] = useState<Json>({ body: [props.grid] });
  current = getAt(item, ['body', 0]) as JsonObject;
  return (
    <EditorContext.Provider
      value={{
        profile: DOCUMENT_PROFILE,
        forms: {},
        update: (path, value) => setItem((now) => setAt(now, path, value)),
        problems: [],
        values: new Map(),
      }}
    >
      <GridInspector block={current} path={['body', 0]} />
    </EditorContext.Provider>
  );
}

const render = async (grid: JsonObject = nine) => {
  renderBlock(Harness as never, { grid } as never, {});
  await screen.findByTestId('grid-editor-map');
};

const button = (name: string) => screen.getByRole('button', { name });
const selected = () =>
  within(screen.getByRole('grid'))
    .getAllByRole('gridcell', { selected: true })
    .map((found) => found.getAttribute('data-cell'));

describe('grid tools', () => {
  it('merges, splits and formats with the keyboard only', async () => {
    await render();
    // One tab stop into the map, then arrows; Shift extends.
    await userEvent.tab();
    expect(screen.getByRole('gridcell', { name: 'Row 1, column 1' })).toHaveFocus();
    await userEvent.keyboard('{ArrowRight}{Shift>}{ArrowRight}{ArrowDown}{/Shift}');
    expect(selected()).toEqual(['1,0', '2,0', '1,1', '2,1']);
    await userEvent.tab();
    expect(button('Merge cells')).toHaveFocus();
    await userEvent.keyboard('{Enter}');
    expect(drawn(current)).toEqual(['a bcef bcef', 'd bcef bcef', 'g h i']);
    // The merge button is disabled now: tab on to the split button from the map.
    screen.getByRole('gridcell', { name: 'Row 1, column 2' }).focus();
    await userEvent.tab();
    expect(button('Split cells')).toHaveFocus();
    await userEvent.keyboard('{Enter}');
    expect(drawn(current)).toEqual(['a bcef .', 'd . .', 'g h i']);
  });

  it('sets every selected cell together and keeps what it does not show', async () => {
    await render({ ...nine, rows: [{ cells: [cell('a', { unknown: 1 }), cell('b'), cell('c')] }] });
    const map = screen.getByRole('grid');
    const user = userEvent.setup();
    await user.click(within(map).getByRole('gridcell', { name: 'Row 1, column 1' }));
    await user.keyboard('{Shift>}');
    await user.click(within(map).getByRole('gridcell', { name: 'Row 1, column 2' }));
    await user.keyboard('{/Shift}');
    await userEvent.type(screen.getByLabelText('Background'), 'muted');
    await userEvent.type(screen.getByLabelText('Left padding (mm)'), '3');
    await userEvent.selectOptions(screen.getByLabelText('Vertical alignment'), 'middle');
    await userEvent.selectOptions(screen.getByLabelText('Row height'), 'min');
    await userEvent.selectOptions(screen.getByLabelText('Column width'), 'mm');
    await userEvent.click(button('Bottom'));
    const look = {
      fill: { color: 'muted' },
      padding: { left: 3 },
      verticalAlign: 'middle',
      borders: { bottom: { width: 0.5 } },
    };
    expect(getAt(current, ['rows', 0])).toEqual({
      height: { min: 10 },
      cells: [{ ...cell('a', { unknown: 1 }), ...look }, { ...cell('b'), ...look }, cell('c')],
    });
    expect(current.columns).toEqual([{ mm: 30 }, { mm: 30 }, { fr: 2 }]);
    await userEvent.selectOptions(screen.getByLabelText('Vertical alignment'), '');
    expect(getAt(current, ['rows', 0, 'cells', 0, 'verticalAlign'])).toBeUndefined();
  });

  it('adds and removes rows and columns', async () => {
    await render(newBlock('grid'));
    await userEvent.click(button('Add row below'));
    await userEvent.click(button('Add column after'));
    expect(drawn(current)).toEqual(['. . .', '. . .', '. . .']);
    await waitFor(() => expect(selected()).toEqual(['1,1']));
    await userEvent.click(button('Remove rows'));
    await userEvent.click(button('Remove columns'));
    await userEvent.click(button('Remove columns'));
    expect(drawn(current)).toEqual(['.', '.']);
    expect(button('Remove columns')).toBeDisabled();
  });
});
