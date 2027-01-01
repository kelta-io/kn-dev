/** `kn.report-page`'s web renderer over the core's models (kn-dev spec p11/02 R34–R40). */
import type { RenderModelReportPage } from '@kn/protocol';
import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import type { ReactNode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { fixtureNode } from '../testing/reportFixture.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { ChildNodeContext } from '../view-runtime/runtime.ts';
import pivot from './conformance/kn.pivot.json' with { type: 'json' };
import compact from './conformance/kn.report-page.compact.json' with { type: 'json' };
import downloads from './conformance/kn.report-page.download.json' with { type: 'json' };
import page from './conformance/kn.report-page.json' with { type: 'json' };
import messages from './conformance/kn.report-page.messages.json' with { type: 'json' };
import share from './conformance/kn.report-page.share.json' with { type: 'json' };
import { ReportPageNode } from './ReportPage.tsx';

const at = (fixture: unknown, steps: number): RenderModelReportPage =>
  fixtureNode(fixture, 'report-page', steps).model as RenderModelReportPage;

function Child({ id }: { readonly id: string }): ReactNode {
  return <span data-testid={`child-${id}`} />;
}

function draw(model: RenderModelReportPage | undefined) {
  const dispatch = vi.fn();
  const props = {
    testId: 'view-node-n',
    nodeId: 'n',
    props: {},
    model,
    slots: { children: <span>body</span> },
    slotIds: {},
    on: {},
    dispatch,
    pending: false,
  } as unknown as ViewComponentProps<RenderModelReportPage>;
  renderBlock(
    <ChildNodeContext.Provider value={Child}>
      <ReportPageNode {...props} />
    </ChildNodeContext.Provider>,
  );
  return dispatch;
}

describe('the header', () => {
  it('names the report, who can open it and when it was built', () => {
    draw(at(page, 4));
    expect(screen.getByRole('heading', { level: 1 }).textContent).toBe('Sales by region');
    expect(screen.getByTestId('kn-report-audience').textContent).toBe('blocks.report.audience.private');
    expect(screen.getByTestId('kn-report-built').textContent).toBe('blocks.report.built.now');
    expect(screen.getByText('body')).toBeTruthy();
  });

  it('offers what the model holds and nothing else', () => {
    const dispatch = draw(at(page, 4));
    const bar = screen.getAllByTestId('kn-report-action');
    expect(bar.map((button) => button.dataset.key)).toEqual(['refresh', 'share', 'copy']);
    fireEvent.click(bar[1] as HTMLElement);
    expect(dispatch).toHaveBeenCalledWith('action', { key: 'share' });
  });

  it('has no menu when no action goes there', () => {
    const model = at(page, 4);
    draw({ ...model, actions: model.actions.filter((action) => action.place === 'bar') });
    expect(screen.queryByTestId('kn-report-more')).toBeNull();
  });

  it('is busy while a run is on', () => {
    draw({ ...at(page, 4), busy: true });
    expect(screen.getByTestId('kn-report-page').getAttribute('aria-busy')).toBe('true');
    expect(screen.getAllByTestId('kn-report-action')[0]?.getAttribute('aria-busy')).toBe('true');
  });
});

describe('the report as a file (kn-dev spec p11/05 R27, R29)', () => {
  const offered: RenderModelReportPage = {
    ...at(page, 4),
    download: {
      label: 'Download',
      items: [
        { key: 'pdf', label: 'PDF' },
        { key: 'csv', label: 'CSV', disabled: { reason: 'You need permission to export records.' } },
      ],
    },
  };

  it('has the menu the core made', () => {
    const made = at(downloads, 2);
    draw(made);
    expect(screen.queryByTestId('kn-report-download')).not.toBeNull();
    expect(made.download?.items.map(({ key }) => key)).toContain('pdf');
  });

  it('asks for a format, and says why one is off', async () => {
    const user = userEvent.setup();
    const dispatch = draw(offered);
    await user.click(screen.getByTestId('kn-report-download'));
    const off = screen.getByTestId('kn-report-download-csv');
    expect(off.getAttribute('aria-disabled')).toBe('true');
    expect(off.textContent).toContain('You need permission');
    await user.click(screen.getByTestId('kn-report-download-pdf'));
    expect(dispatch.mock.calls).toEqual([['download', { key: 'pdf' }]]);
  });

  it('print line: is there after a print, leaves, and only where there is a PDF', () => {
    const dispatch = draw(offered);
    expect(screen.queryByTestId('kn-report-print')).toBeNull();
    fireEvent(window, new Event('beforeprint'));
    const line = screen.getByTestId('kn-report-print');
    expect(line.className).toContain('print:hidden');
    fireEvent.click(within(line).getByRole('button', { name: 'Dismiss' }));
    expect(screen.queryByTestId('kn-report-print')).toBeNull();
    fireEvent(window, new Event('beforeprint'));
    fireEvent.click(within(screen.getByTestId('kn-report-print')).getByRole('button', { name: 'Download' }));
    expect(dispatch).toHaveBeenCalledWith('download', { key: 'pdf' });
  });

  it('print line: is not there for a person who may not download', () => {
    draw(at(page, 4));
    fireEvent(window, new Event('beforeprint'));
    expect(screen.queryByTestId('kn-report-print')).toBeNull();
  });
});

describe('the parameters', () => {
  it('are inputs in a wide page, with a clear button where the model has one', () => {
    const model = at(page, 7);
    const dispatch = draw(model);
    expect(screen.getAllByTestId(/^child-report-param-/)).toHaveLength(3);
    const clearable = model.parameters.items.filter((item) => item.clearLabel !== null);
    const buttons = screen.queryAllByTestId('kn-report-clear');
    expect(buttons.map((button) => button.dataset.key)).toEqual(clearable.map((item) => item.key));
    for (const button of buttons) fireEvent.click(button);
    expect(dispatch.mock.calls).toEqual(clearable.map((item) => ['clear', { key: item.key }]));
  });

  it('are chips that open a sheet in a narrow page', () => {
    const dispatch = draw(at(compact, 4));
    const chips = screen.getAllByTestId('kn-report-chip');
    expect(chips.map((chip) => chip.dataset.key)).toEqual(['period', 'stage', 'above']);
    expect(screen.queryByTestId('kn-report-sheet')).toBeNull();
    fireEvent.click(chips[0] as HTMLElement);
    expect(dispatch).toHaveBeenCalledWith('sheet', { open: true });
  });

  it('close the sheet by its button', () => {
    const dispatch = draw(at(compact, 5));
    const sheet = within(screen.getByTestId('kn-report-sheet'));
    expect(sheet.getAllByTestId(/^child-report-param-/)).toHaveLength(3);
    fireEvent.click(sheet.getByRole('button', { name: 'blocks.report.done' }));
    expect(dispatch).toHaveBeenCalledWith('sheet', { open: false });
  });
});

describe('the notices', () => {
  it('say what happened, run their action and go away', () => {
    const dispatch = draw(at(messages, 8));
    const [address, background] = screen.getAllByTestId('kn-report-notice');
    expect(address?.dataset.key).toBe('address');
    expect(address?.getAttribute('role')).toBe('status');
    fireEvent.click(within(address as HTMLElement).getByRole('button', { name: 'blocks.report.dismiss' }));
    expect(dispatch).toHaveBeenLastCalledWith('dismiss', { key: 'address' });
    fireEvent.click(within(background as HTMLElement).getByRole('button', { name: 'blocks.report.open' }));
    expect(dispatch).toHaveBeenLastCalledWith('notice', { key: 'background' });
  });
});

describe('a question', () => {
  it('takes a name', () => {
    const dispatch = draw(at(page, 8));
    fireEvent.change(screen.getByTestId('kn-report-dialog-input'), { target: { value: 'New' } });
    expect(dispatch).toHaveBeenLastCalledWith('input', { value: 'New' });
    fireEvent.click(screen.getByTestId('kn-report-dialog-submit'));
    expect(dispatch).toHaveBeenLastCalledWith('submit');
  });

  it('takes a folder', () => {
    const model = at(page, 12);
    const dispatch = draw(model);
    const value = model.dialog?.choices?.options.at(-1)?.value;
    expect(value).not.toBe('');
    fireEvent.change(screen.getByTestId('kn-report-dialog-choice'), { target: { value } });
    expect(dispatch).toHaveBeenLastCalledWith('choose', { value });
  });

  it('shows what publishing does before it is confirmed', () => {
    draw(at(page, 16));
    expect(within(screen.getByTestId('kn-report-warnings')).getAllByRole('listitem')).toHaveLength(2);
    expect(screen.getByTestId('kn-report-dialog-submit').textContent).toBe('blocks.report.dialog.publish.submit');
  });
});

describe('the share dialog', () => {
  it('has the three choices', () => {
    const dispatch = draw(at(share, 6));
    const modes = screen.getAllByTestId('kn-report-share-mode');
    expect(modes.map((mode) => mode.dataset.key)).toEqual(['private', 'people', 'everyone']);
    fireEvent.click(within(modes[2] as HTMLElement).getByRole('radio'));
    expect(dispatch).toHaveBeenLastCalledWith('mode', { key: 'everyone' });
  });

  it('finds, adds, changes and removes, each at once', () => {
    const dispatch = draw(at(share, 9));
    fireEvent.change(screen.getByTestId('kn-report-share-search'), { target: { value: 'gra' } });
    expect(dispatch).toHaveBeenLastCalledWith('search', { text: 'gra' });
    const [grace, sales] = screen.getAllByTestId('kn-report-share-result');
    expect((sales as HTMLButtonElement).disabled).toBe(true);
    fireEvent.click(grace as HTMLElement);
    expect(dispatch).toHaveBeenLastCalledWith('add', { id: 'u2' });
    const person = within(screen.getByTestId('kn-report-share-person'));
    fireEvent.change(person.getByRole('combobox', { name: 'Sales' }), { target: { value: 'edit' } });
    expect(dispatch).toHaveBeenLastCalledWith('access', { id: 's1', access: 'edit' });
    fireEvent.click(person.getByRole('button'));
    expect(dispatch).toHaveBeenLastCalledWith('remove', { id: 's1' });
  });

  it('asks before the report is everyone’s', () => {
    const dispatch = draw(at(share, 13));
    const confirm = within(screen.getByTestId('kn-report-share-confirm'));
    expect(confirm.getAllByRole('listitem')).toHaveLength(1);
    fireEvent.click(screen.getByTestId('kn-report-share-confirm-submit'));
    expect(dispatch).toHaveBeenLastCalledWith('submit');
    fireEvent.click(confirm.getByRole('button', { name: 'blocks.report.dialog.cancel' }));
    expect(dispatch).toHaveBeenLastCalledWith('cancel');
  });

  it('copies the address without the reader’s choices', async () => {
    const writeText = vi.fn(() => Promise.resolve());
    vi.stubGlobal('navigator', { ...navigator, clipboard: { writeText } });
    window.history.replaceState(null, '', '/app/reports/r1?p.stage=won#x');
    draw(at(share, 6));
    fireEvent.click(screen.getByTestId('kn-report-share-copy'));
    expect(writeText).toHaveBeenCalledWith(`${window.location.origin}/app/reports/r1`);
    await waitFor(() => expect(screen.getByText('Link copied')).toBeTruthy());
    vi.unstubAllGlobals();
  });
});

describe('the drawer of a figure', () => {
  it('shows the figure, how it moved, the records and the list', () => {
    const dispatch = draw(at(pivot, 6));
    const drill = within(screen.getByTestId('kn-report-drill'));
    expect(drill.getByTestId('kn-report-drill-figure').textContent).toBe('⟦integer:10⟧');
    expect(drill.getByTestId('kn-report-drill-moved').textContent).toBe('blocks.report.drill.moved');
    expect(drill.getAllByTestId('kn-report-drill-row')).toHaveLength(1);
    expect(drill.getByRole('link', { name: 'One' }).getAttribute('href')).toContain('core.app.record');
    expect(drill.getByTestId('kn-report-drill-list').getAttribute('href')).toContain('core.app.records');
    fireEvent.keyDown(screen.getByTestId('kn-report-drill'), { key: 'Escape' });
    expect(dispatch).toHaveBeenLastCalledWith('close');
  });
});

it('waits for its model', () => {
  draw(undefined);
  expect(screen.getByTestId('kn-report-loading')).toBeTruthy();
});

describe('the way to the builder (kn-dev spec p11/04 R1)', () => {
  const withEdit = (edit: object): RenderModelReportPage => {
    const model = at(page, 4);
    const others = model.actions.filter(({ key }) => key !== 'edit');
    return { ...model, actions: [{ key: 'edit', label: 'Edit', place: 'bar', ...edit }, ...others] } as never;
  };

  it('is a link', () => {
    draw(withEdit({ link: { route: 'core.app.report-edit', params: { id: 'rpt_1' } } }));
    const edit = screen.getByRole('link', { name: 'Edit' });
    expect(edit).toHaveAttribute('href');
    expect(edit).toHaveAttribute('data-testid', 'kn-report-action');
  });

  it('is off with its reason when a part of the report is kept from the person', () => {
    const dispatch = draw(withEdit({ disabled: { reason: 'It reads what you may not see.' } }));
    const edit = screen.getByRole('button', { name: 'Edit' });
    expect(edit).toHaveAttribute('aria-disabled', 'true');
    expect(edit).toHaveAccessibleDescription('It reads what you may not see.');
    fireEvent.click(edit);
    expect(dispatch).not.toHaveBeenCalled();
  });
});
