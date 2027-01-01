/**
 * `RecordListNode` draws the selection of the core's `kn.record-list` model (kn-dev spec p8/26 R1,
 * R6, R7): a multi-select grid, row checkboxes, the bar, the confirmation, the job's panel and the
 * Export menu, and sends the model's events. The model here is hand-made; the core's own cases are
 * kn-protocol's `render/models/kn.record-list.selection.json`.
 */
import type { RenderModelRecordList } from '@kn/protocol';
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { RecordListNode } from './RecordListNode.tsx';

const cell = (text: string) => ({ text });
const row = (key: string, title: string, selected: boolean) => ({
  key,
  link: null,
  cells: [cell(title)],
  selected,
  title,
});

function model(extra: Partial<RenderModelRecordList> = {}): RenderModelRecordList {
  return {
    status: 'ready',
    title: 'Items',
    list: { status: 'ready', fetching: false, error: null },
    columns: [{ field: 'name', label: 'Name', sortable: false, sort: null }],
    rows: [row('a', 'Alpha', true), row('b', 'Beta', false), row('c', 'Gamma', false)],
    selection: {
      mode: 'ids',
      count: 1,
      total: 3,
      allOnPage: false,
      headerState: 'mixed',
      headerLabel: 'Select all rows on this page',
      rowLabel: 'Select row',
      announce: '1 selected',
      limit: 10000,
    },
    bar: {
      label: 'Selected records',
      countText: '1 selected',
      count: 1,
      clearLabel: 'Clear selection',
      selectAll: { label: 'Select all 3 matching records' },
      notice: null,
      actions: [{ key: 'publish', label: 'Publish' }],
      menu: [{ key: 'archive', label: 'Archive' }],
      menuLabel: 'More actions',
    },
    ...extra,
  } as RenderModelRecordList;
}

function draw(value: RenderModelRecordList) {
  const dispatch = vi.fn();
  renderBlock(
    <RecordListNode
      testId="view-node-list"
      nodeId="list"
      props={{}}
      model={value}
      slots={{}}
      slotIds={{}}
      on={{}}
      dispatch={dispatch}
      pending={false}
    />,
  );
  return dispatch;
}

describe('RecordListNode', () => {
  it('selectable draws a grid with aria-multiselectable, row checkboxes and keys', async () => {
    const user = userEvent.setup();
    const dispatch = draw(model());
    const grid = screen.getByRole('grid', { name: 'Items' });
    expect(grid).toHaveAttribute('aria-multiselectable', 'true');
    const rows = within(grid).getAllByRole('row');
    expect(rows[1]).toHaveAttribute('aria-selected', 'true');
    expect(rows[2]).toHaveAttribute('aria-selected', 'false');
    // The header is mixed; each row's box is named by the row's title.
    expect(screen.getByRole('checkbox', { name: 'Select all rows on this page' })).toHaveAttribute(
      'aria-checked',
      'mixed',
    );
    expect(screen.getByRole('checkbox', { name: 'Select row Alpha' })).toBeChecked();
    expect(screen.getByRole('status')).toHaveTextContent('1 selected');
    expect(screen.getByRole('region', { name: 'Selected records' })).toBeInTheDocument();

    // A click toggles the row and does not open it; Space on the focused box does the same.
    await user.click(screen.getByTestId('select-row-1'));
    expect(dispatch).toHaveBeenLastCalledWith('select', { key: 'b' });
    screen.getByTestId('select-row-2').focus();
    await user.keyboard(' ');
    expect(dispatch).toHaveBeenLastCalledWith('select', { key: 'c' });
    expect(dispatch).not.toHaveBeenCalledWith('open', expect.anything());

    // Shift+Space and Shift+click extend the range from the last toggled row; Shift+Arrow moves and extends.
    await user.keyboard('{Shift>} {/Shift}');
    expect(dispatch).toHaveBeenLastCalledWith('selectRange', { from: 'c', to: 'c' });
    screen.getByTestId('select-row-0').focus();
    await user.keyboard('{Shift>}{ArrowDown}{/Shift}');
    expect(dispatch).toHaveBeenLastCalledWith('selectRange', { from: 'a', to: 'b' });
    expect(screen.getByTestId('select-row-1')).toHaveFocus();

    // Ctrl+A selects the page, Escape clears, the header toggles the page.
    await user.keyboard('{Control>}a{/Control}');
    expect(dispatch).toHaveBeenLastCalledWith('selectPage', { on: true });
    await user.keyboard('{Escape}');
    expect(dispatch).toHaveBeenLastCalledWith('clearSelection');
    await user.click(screen.getByTestId('select-page'));
    expect(dispatch).toHaveBeenLastCalledWith('selectPage');
  });

  it('draws the bar and sends its events', async () => {
    const user = userEvent.setup();
    const dispatch = draw(model());
    await user.click(screen.getByTestId('bulk-action-publish'));
    expect(dispatch).toHaveBeenLastCalledWith('barAction', { key: 'publish' });
    await user.click(screen.getByTestId('bulk-select-all'));
    expect(dispatch).toHaveBeenLastCalledWith('selectAllMatching');
    await user.click(screen.getByTestId('bulk-clear'));
    expect(dispatch).toHaveBeenLastCalledWith('clearSelection');
    await user.click(screen.getByRole('button', { name: 'More actions' }));
    await user.click(await screen.findByTestId('bulk-action-archive'));
    expect(dispatch).toHaveBeenLastCalledWith('barAction', { key: 'archive' });
  });

  it('draws the confirmation with a check first, and the job panel in place of the bar', async () => {
    const user = userEvent.setup();
    const confirm = {
      action: 'publish',
      title: 'Publish 30 records?',
      message: 'This runs Publish.',
      count: 30,
      titles: ['Alpha', 'Beta'],
      more: 'and 28 more',
      confirmLabel: 'Run',
      cancelLabel: 'Cancel',
      check: { label: 'Check first' },
      busy: false,
      error: null,
    };
    const dispatch = draw(model({ bulkConfirm: confirm } as Partial<RenderModelRecordList>));
    expect(screen.getByRole('dialog', { name: 'Publish 30 records?' })).toBeInTheDocument();
    await user.click(screen.getByTestId('bulk-check'));
    expect(dispatch).toHaveBeenLastCalledWith('confirmBulk', { dryRun: true });
    await user.click(screen.getByTestId('bulk-confirm-run'));
    expect(dispatch).toHaveBeenLastCalledWith('confirmBulk', {});
  });

  it('shows the job, its failures and the export menu', async () => {
    const user = userEvent.setup();
    const job = {
      status: 'completed',
      dryRun: false,
      label: 'Publish',
      text: '3 of 3 · 2 done · 1 failed',
      processed: 3,
      total: 3,
      succeeded: 2,
      failed: 1,
      percent: 100,
      narrowed: null,
      outcome: 'Done',
      final: true,
      cancel: null,
      failures: {
        status: 'ready',
        title: 'Failed records',
        rows: [{ key: 'b', title: 'Beta', message: 'The record is locked.', code: 'RECORD_LOCKED', field: null }],
        more: null,
        loadingText: 'Loading',
        errorText: 'Error',
      },
      download: { label: 'Download results' },
      retry: { label: 'Retry failed', count: 1 },
      runForReal: null,
      dismissLabel: 'Dismiss',
    };
    const exporting = {
      label: 'Export',
      items: [{ key: 'view', label: 'This view' }],
      formats: [{ value: 'csv', label: 'CSV' }],
      notice: null,
      disabled: null,
    };
    const dispatch = draw(
      model({ bulkJob: job, bar: undefined, export: exporting } as unknown as Partial<RenderModelRecordList>),
    );
    expect(screen.queryByTestId('bulk-bar')).toBeNull();
    expect(screen.getByRole('progressbar')).toHaveAttribute('aria-valuenow', '100');
    expect(screen.getByTestId('bulk-failure-b')).toHaveTextContent('The record is locked.');
    await user.click(screen.getByTestId('bulk-job-retry'));
    expect(dispatch).toHaveBeenLastCalledWith('retryFailed');
    await user.click(screen.getByTestId('bulk-job-download'));
    expect(dispatch).toHaveBeenLastCalledWith('downloadResults');
    await user.click(screen.getByTestId('bulk-job-dismiss'));
    expect(dispatch).toHaveBeenLastCalledWith('dismissJob');
    await user.click(screen.getByTestId('export-menu'));
    await user.click(await screen.findByTestId('export-view-csv'));
    expect(dispatch).toHaveBeenLastCalledWith('export', { scope: 'view', format: 'csv' });
  });

  it('draws an empty list with its own words and hint', () => {
    draw(model({ rows: [], emptyText: 'No reports yet', emptyHint: 'Ask an assistant for one.' }));
    expect(screen.getByText('No reports yet')).toBeVisible();
    expect(screen.getByText('Ask an assistant for one.')).toBeVisible();
  });

  it('draws no selection column without a selection', () => {
    const { selection: _s, bar: _b, ...bare } = model();
    draw(bare);
    expect(screen.queryByRole('grid')).toBeNull();
    expect(screen.queryByRole('checkbox')).toBeNull();
  });

  it('offers a report of the list where the core does', async () => {
    const dispatch = draw(model({ report: { label: 'Report on this list' } } as Partial<RenderModelRecordList>));
    await userEvent.setup().click(screen.getByRole('button', { name: 'Report on this list' }));
    expect(dispatch).toHaveBeenLastCalledWith('report');
  });
});
