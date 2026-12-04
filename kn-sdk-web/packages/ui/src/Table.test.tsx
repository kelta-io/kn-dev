import { render, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { SortHeader, Table, TableBody, TableCell, TableHead, TableHeaderCell, TableRow } from './Table.tsx';

describe('Table', () => {
  it('has column headers with scope and a sortable header with aria-sort', async () => {
    const onSort = vi.fn();
    render(
      <Table aria-label="Collections" testId="table">
        <TableHead>
          <tr>
            <SortHeader label="Name" direction="ascending" onSort={onSort} testId="header-name" />
            <TableHeaderCell>Display name</TableHeaderCell>
          </tr>
        </TableHead>
        <TableBody>
          <TableRow testId="row-0">
            <TableCell>tasks</TableCell>
            <TableCell>Tasks</TableCell>
          </TableRow>
        </TableBody>
      </Table>,
    );
    const table = screen.getByRole('table', { name: 'Collections' });
    expect(table).toHaveAttribute('data-testid', 'table');
    const header = screen.getByTestId('header-name');
    expect(header).toHaveAttribute('aria-sort', 'ascending');
    expect(header).toHaveAttribute('scope', 'col');
    await userEvent.tab();
    expect(screen.getByRole('region', { name: 'Collections' })).toHaveFocus();
    await userEvent.tab();
    expect(within(header).getByRole('button', { name: 'Name' })).toHaveFocus();
    await userEvent.keyboard('{Enter}');
    expect(onSort).toHaveBeenCalledOnce();
    onSort.mockClear();
    await userEvent.click(within(header).getByRole('button', { name: 'Name' }));
    expect(onSort).toHaveBeenCalledOnce();
    expect(screen.getByTestId('row-0')).toHaveTextContent('tasksTasks');
  });

  it('numeric cells are tabular and right-aligned', () => {
    // Kn-dev spec ops/ui-ledger R9: a number's cell and header carry `data-numeric`.
    render(
      <Table aria-label="Amounts">
        <TableHead>
          <tr>
            <TableHeaderCell data-numeric testId="amount-header">
              Amount
            </TableHeaderCell>
          </tr>
        </TableHead>
        <TableBody>
          <TableRow>
            <TableCell data-numeric>1,250.00</TableCell>
          </TableRow>
        </TableBody>
      </Table>,
    );
    const cell = screen.getByText('1,250.00');
    expect(cell.className).toContain('data-numeric:text-right');
    expect(cell.className).toContain('data-numeric:tabular-nums');
    expect(cell).toHaveAttribute('data-numeric');
    expect(screen.getByTestId('amount-header').className).toContain('data-numeric:text-right');
    expect(screen.getByRole('table').className).toContain('tabular-nums');
  });

  it('sorted header carries aria-sort', () => {
    // R15: the sorted column is fg and semibold with an arrow and `aria-sort`; the others say none.
    render(
      <Table aria-label="Sorted">
        <TableHead>
          <tr>
            <SortHeader label="Name" direction="descending" onSort={() => undefined} testId="sorted" />
            <SortHeader label="Owner" direction="none" onSort={() => undefined} testId="unsorted" />
          </tr>
        </TableHead>
      </Table>,
    );
    const sorted = screen.getByTestId('sorted');
    expect(sorted).toHaveAttribute('aria-sort', 'descending');
    expect(sorted.className).toContain('aria-[sort=descending]:font-semibold');
    expect(sorted.className).toContain('aria-[sort=descending]:text-fg');
    expect(sorted.querySelector('svg')).not.toBeNull();
    expect(screen.getByTestId('unsorted')).toHaveAttribute('aria-sort', 'none');
  });
});
