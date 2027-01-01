/** The builder as a whole, over the shared core and a server that says yes (kn-dev spec p11/04). */
import type { CoreRuntime } from '@kn/ui-core';
import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import { StrictMode } from 'react';
import { beforeAll, beforeEach, describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { fakePort, START } from '../testing/reportBuilder.ts';
import { ReportCore } from '../testing/reportCore.tsx';
import { loadTestReportCore } from '../testing/testCore.ts';
import { draftKey, keepDraft } from './draft.ts';
import { HANDED_QUERY, handReport, takeHanded } from './handover.ts';
import type { BuilderPort } from './port.ts';
import { ReportBuilder } from './ReportBuilder.tsx';

let runtime: CoreRuntime;
beforeAll(async () => {
  runtime = await loadTestReportCore();
});
beforeEach(() => {
  window.innerWidth = 1440;
});

async function open(change: Partial<BuilderPort> = {}, report: string | null = 'rpt_1') {
  const port = fakePort(change);
  const view = renderBlock(
    <ReportCore runtime={runtime}>
      <ReportBuilder port={port} report={report ?? undefined} />
    </ReportCore>,
  );
  await screen.findByTestId(report === null ? 'kn-report-builder-start' : 'kn-report-builder');
  return { ...view, port };
}

const chips = (shelf: string): string[] =>
  within(screen.getByTestId(`kn-report-builder-shelf-${shelf}`))
    .queryAllByTestId('kn-report-builder-chip')
    .map((chip) => chip.textContent ?? '');

describe('the data screen', () => {
  it('draws the report it opened, with its figures', async () => {
    await open();
    expect(screen.getByTestId('kn-report-builder-title')).toHaveValue('Orders by region');
    await waitFor(() => expect(screen.getByTestId('kn-pivot')).toBeInTheDocument(), { timeout: 3000 });
    expect(chips('rows')).toHaveLength(1);
  });

  it('adds a field where it usually goes, and undoes it', async () => {
    await open();
    const fields = await screen.findAllByTestId('kn-report-builder-field');
    const quantity = fields.find((one) => one.textContent?.includes('Quantity')) as HTMLElement;
    fireEvent.click(quantity);
    expect(chips('values')).toHaveLength(2);
    expect(screen.getByTestId('kn-report-builder-said')).toHaveTextContent('Quantity');
    fireEvent.click(screen.getByTestId('kn-report-builder-undo'));
    expect(chips('values')).toHaveLength(1);
  });

  it('says it needs a wider screen', () => {
    window.innerWidth = 800;
    renderBlock(<ReportBuilder port={fakePort()} report="rpt_1" />);
    expect(screen.getByTestId('kn-report-builder-narrow')).toBeInTheDocument();
  });
});

describe('the layout screen', () => {
  it('draws the page and adds a block', async () => {
    await open();
    await waitFor(() => expect(screen.getByTestId('kn-pivot')).toBeInTheDocument(), { timeout: 3000 });
    fireEvent.mouseDown(screen.getByTestId('kn-report-builder-layout'), { button: 0 });
    const page = await screen.findByTestId('kn-report-builder-page');
    await waitFor(() => expect(within(page).getByTestId('kn-pivot')).toBeInTheDocument());
    const blocks = screen.getAllByTestId('kn-report-builder-block');
    await act(async () => {
      fireEvent.click(blocks.find(({ dataset }) => dataset.block === 'kn.text') as HTMLElement);
    });
    expect(screen.getAllByTestId('kn-report-builder-outline-item')).toHaveLength(2);
    await waitFor(() => expect(within(page).getByTestId('kn-text')).toBeInTheDocument(), { timeout: 3000 });
  });

  it('the keys go on from the row beside the one removed', async () => {
    await open();
    await waitFor(() => expect(screen.getByTestId('kn-pivot')).toBeInTheDocument(), { timeout: 3000 });
    fireEvent.mouseDown(screen.getByTestId('kn-report-builder-layout'), { button: 0 });
    await screen.findByTestId('kn-report-builder-page');
    const text = screen.getAllByTestId('kn-report-builder-block').find(({ dataset }) => dataset.block === 'kn.text');
    await act(async () => {
      fireEvent.click(text as HTMLElement);
    });
    const rows = () => screen.queryAllByTestId('kn-report-builder-outline-item');
    await act(async () => {
      fireEvent.keyDown(rows()[1] as HTMLElement, { key: 'Delete' });
    });
    await waitFor(() => expect(rows()[0]).toHaveFocus());
    await act(async () => {
      fireEvent.keyDown(rows()[0] as HTMLElement, { key: 'Delete' });
    });
    await waitFor(() => expect(screen.getAllByTestId('kn-report-builder-block')[0]).toHaveFocus());
  });
});

describe('a new report', () => {
  it('starts from what the person chooses', async () => {
    const create = vi.fn(fakePort().create);
    await open({ create }, null);
    const [orders] = await screen.findAllByTestId('kn-report-builder-source');
    await act(async () => {
      fireEvent.click(orders as HTMLElement);
    });
    await screen.findByTestId('kn-report-builder');
    expect(chips('values')).toHaveLength(1);
    fireEvent.click(screen.getByTestId('kn-report-builder-save'));
    fireEvent.change(await screen.findByTestId('kn-report-builder-naming-title'), { target: { value: 'Mine' } });
    fireEvent.click(screen.getByTestId('kn-report-builder-naming-save'));
    await waitFor(() => expect(create).toHaveBeenCalled());
    expect(create.mock.calls[0]?.[0]).toMatchObject({ title: 'Mine', definition: { datasets: START.datasets } });
  });
});

const Leaving = () => null;

describe('a report begun from a list (kn-dev spec p11/07 R12)', () => {
  function tab() {
    const kept = new Map<string, string>();
    return {
      getItem: (key: string) => kept.get(key) ?? null,
      setItem: (key: string, value: string) => void kept.set(key, value),
      removeItem: (key: string) => void kept.delete(key),
    };
  }
  const begun = { ...START, datasets: START.datasets.map((one) => ({ ...one, rows: [] })) };
  const unsaved = { written: { title: 'Mine', description: null, definition: START }, base: null, etag: null };

  function build(drafts: ReturnType<typeof tab>, query: Readonly<Record<string, string>> = HANDED_QUERY) {
    renderBlock(
      <StrictMode>
        <ReportCore runtime={runtime}>
          <ReportBuilder port={fakePort()} />
        </ReportCore>
      </StrictMode>,
      { query, userId: 'u1', editing: { drafts, Leaving } },
    );
  }

  it('is taken up once, as a new report', async () => {
    const drafts = tab();
    handReport(drafts, 'u1', begun);
    build(drafts);
    expect(await screen.findByTestId('kn-report-builder')).toBeTruthy();
    expect(chips('rows')).toHaveLength(0);
    expect(takeHanded(drafts, 'u1')).toBeNull();
    expect(screen.queryByTestId('kn-report-builder-resume')).toBeNull();
  });

  it('keeps an unsaved report until the person says to replace it', async () => {
    const drafts = tab();
    keepDraft(drafts, draftKey(null, 'u1'), unsaved);
    handReport(drafts, 'u1', begun);
    build(drafts);
    const resume = await screen.findByTestId('kn-report-builder-resume');
    expect(drafts.getItem(draftKey(null, 'u1'))).not.toBeNull();
    fireEvent.click(within(resume).getByRole('button', { name: 'Continue' }));
    await waitFor(() => expect(screen.getByTestId('kn-report-builder-title')).toHaveValue('Mine'));
    expect(chips('rows')).toHaveLength(1);
  });

  it('is left alone by an address that does not ask for it', async () => {
    const drafts = tab();
    handReport(drafts, 'u1', begun);
    build(drafts, {});
    expect(await screen.findByTestId('kn-report-builder-start')).toBeTruthy();
    expect(takeHanded(drafts, 'u1')).not.toBeNull();
  });
});
