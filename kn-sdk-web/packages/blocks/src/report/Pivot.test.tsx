/** `kn.pivot`'s web renderer over the core's models (kn-dev spec p11/02 R37, R38). */
import type { RenderModelPivot, RenderModelPivotRow } from '@kn/protocol';
import { fireEvent, screen, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { fixtureNode } from '../testing/reportFixture.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import wide from './conformance/kn.pivot.json' with { type: 'json' };
import shading from './conformance/kn.pivot.shading.json' with { type: 'json' };
import compact from './conformance/kn.report-page.compact.json' with { type: 'json' };
import { PivotNode } from './Pivot.tsx';

type Ready = Extract<RenderModelPivot, { data: 'ready' }>;

const WIDE = fixtureNode(wide, 'cross', 4).model as Ready;

function draw(model: RenderModelPivot | undefined) {
  const dispatch = vi.fn();
  const props = {
    testId: 'view-node-n',
    nodeId: 'n',
    props: {},
    model,
    slots: {},
    slotIds: {},
    on: {},
    dispatch,
    pending: false,
  } as ViewComponentProps<RenderModelPivot>;
  renderBlock(<PivotNode {...props} />);
  return dispatch;
}

const cell = (row: number, column: number): HTMLElement => {
  const found = screen
    .getAllByTestId('kn-pivot-cell')
    .find((each) => each.dataset.row === `${row}` && each.dataset.column === `${column}`);
  if (found === undefined) throw new Error(`no cell ${row}, ${column}`);
  return found;
};

/** `WIDE` with `count` rows of its first. */
function long(count: number): Ready {
  const first = WIDE.rows[0] as RenderModelPivotRow;
  return {
    ...WIDE,
    rows: Array.from({ length: count }, (_, at) => ({ ...first, key: `r${at}`, heads: ['North', `Town ${at}`] })),
  };
}

describe('the grid', () => {
  it('is an ARIA grid that counts every row and column', () => {
    draw(WIDE);
    const grid = screen.getByRole('grid', { name: 'Sales' });
    expect(grid.getAttribute('aria-rowcount')).toBe(`${WIDE.rows.length + WIDE.head.length}`);
    expect(grid.getAttribute('aria-colcount')).toBe('5');
    expect(within(grid).getAllByRole('columnheader')).toHaveLength(5);
    expect(within(grid).getByRole('rowheader', { name: 'Kiel' })).toBeTruthy();
    const kinds = [...grid.querySelectorAll('tbody tr')].map((row) => (row as HTMLElement).dataset.kind);
    expect(kinds).toEqual(WIDE.rows.map((row) => row.kind));
  });

  it('draws a figure with its change, and nothing where there is no group', () => {
    draw(WIDE);
    expect(cell(0, 0).textContent).toBe('⟦integer:10⟧ +⟦percent:0.25|digits=1⟧');
    expect(cell(0, 0).title).toBe('⟦integer:8⟧');
    expect(cell(1, 1).textContent).toBe('');
  });

  it('opens the records of a cell by click and by Enter', () => {
    const dispatch = draw(WIDE);
    fireEvent.click(cell(0, 1));
    expect(dispatch).toHaveBeenLastCalledWith('drill', { row: 'r0', column: 1 });
    fireEvent.focus(cell(1, 2));
    fireEvent.keyDown(cell(1, 2), { key: 'Enter' });
    expect(dispatch).toHaveBeenLastCalledWith('drill', { row: 'r1', column: 2 });
    fireEvent.click(cell(1, 1));
    expect(dispatch).toHaveBeenCalledTimes(2);
  });

  it('has one tab stop that the arrows, Home, End and the page keys move', () => {
    draw(WIDE);
    const stops = () => screen.getAllByTestId('kn-pivot-cell').filter((each) => each.tabIndex === 0);
    const press = (key: string, more: object = {}) => fireEvent.keyDown(stops()[0] as HTMLElement, { key, ...more });
    expect(stops()).toEqual([cell(0, 0)]);
    press('ArrowRight');
    expect(document.activeElement).toBe(cell(0, 1));
    press('ArrowDown');
    press('End');
    expect(stops()).toEqual([cell(1, 2)]);
    press('End', { ctrlKey: true });
    expect(stops()).toEqual([cell(WIDE.rows.length - 1, 2)]);
    press('ArrowDown');
    expect(stops()).toEqual([cell(WIDE.rows.length - 1, 2)]);
    press('Home', { ctrlKey: true });
    expect(stops()).toEqual([cell(0, 0)]);
    press('PageDown');
    expect(stops()).toEqual([cell(WIDE.rows.length - 1, 0)]);
  });

  it('keeps the head and the first two row keys in view', () => {
    draw(WIDE);
    expect(screen.getByRole('grid').querySelector('thead')?.className).toContain('sticky');
    const heads = screen.getAllByRole('rowheader').slice(0, 2);
    expect(heads.map((head) => head.style.position)).toEqual(['sticky', 'sticky']);
  });

  it('shades a cell by the model and never by color alone', () => {
    draw(fixtureNode(shading, 'cross').model as Ready);
    expect(cell(0, 0).dataset.hue).toBe('up');
    expect(cell(1, 0).dataset.hue).toBe('down');
    expect(cell(1, 0).textContent).toContain('-0.2');
    expect(cell(0, 1).dataset.hue).toBeUndefined();
  });

  it('draws 200 rows whole, and of more only those in view', () => {
    draw(long(200));
    expect(screen.getAllByTestId('kn-pivot-cell')).toHaveLength(600);
  });

  it('moves the window with the active cell', () => {
    draw(long(5000));
    expect(screen.getAllByTestId('kn-pivot-cell').length).toBeLessThan(150);
    expect(screen.getByRole('grid').getAttribute('aria-rowcount')).toBe('5001');
    fireEvent.keyDown(cell(0, 0), { key: 'End', ctrlKey: true });
    expect(document.activeElement).toBe(cell(4999, 2));
    expect(cell(4999, 2).closest('tr')?.getAttribute('aria-rowindex')).toBe('5001');
  });
});

describe('the outline of a narrow page', () => {
  it('opens a level and the records of a figure', () => {
    const model = fixtureNode(compact, 'cross', 4).model as Ready;
    const dispatch = draw(model);
    expect(screen.queryByRole('grid')).toBeNull();
    const [north] = screen.getAllByTestId('kn-pivot-toggle');
    expect(north?.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(north as HTMLElement);
    expect(dispatch).toHaveBeenLastCalledWith('toggle', { row: 'g0.0' });
    fireEvent.click(screen.getAllByTestId('kn-pivot-cell')[0] as HTMLElement);
    expect(dispatch).toHaveBeenLastCalledWith('drill', { row: 'g0.0', column: 4 });
  });

  it('shows every value of a row under its own name', () => {
    const model = fixtureNode(compact, 'cross', 4).model as Ready;
    const dispatch = draw(model);
    const [amount, count] = screen.getAllByTestId('kn-pivot-cell');
    expect(amount?.getAttribute('aria-label')).toMatch(/^North, Amount: /);
    expect(count?.getAttribute('aria-label')).toMatch(/^North, Number of records: /);
    fireEvent.click(count as HTMLElement);
    expect(dispatch).toHaveBeenLastCalledWith('drill', { row: 'g0.0', column: 5 });
  });

  it('names a figure with the words it shows', () => {
    draw(fixtureNode(compact, 'cross', 4).model as Ready);
    for (const figure of screen.getAllByTestId('kn-pivot-cell')) {
      // The name sets a colon after the label. Colons aside, the words shown stand in it as they are.
      const words = (text: string | null) => (text ?? '').replaceAll(':', '').split(/\s+/).filter(Boolean).join(' ');
      expect(words(figure.getAttribute('aria-label'))).toContain(words(figure.textContent));
    }
  });

  it('draws an open row above its own', () => {
    draw(fixtureNode(compact, 'cross').model as Ready);
    expect(screen.getAllByRole('listitem').map((item) => item.dataset.level)).toEqual([
      '0',
      '1',
      '2',
      '2',
      '1',
      '0',
      '0',
    ]);
  });
});

describe('without a grid', () => {
  it('says there is nothing, waits, or fails', () => {
    draw({ ...WIDE, empty: 'Nothing matches these choices.', rows: [] });
    expect(screen.getByTestId('kn-pivot-empty').textContent).toBe('Nothing matches these choices.');
    draw(undefined);
    draw({ data: 'pending', label: 'Sales' });
    expect(screen.getAllByTestId('kn-pivot-loading')).toHaveLength(2);
    draw({ data: 'error', label: 'Sales' });
    expect(screen.getByTestId('kn-pivot-error')).toBeTruthy();
  });
});
