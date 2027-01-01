/** What the two screens say of a report and do with its page (kn-dev spec p11/04 R9, R12, R15, R18, R21, R22). */
import { ApiError } from '@kn/sdk';
import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { checkedOf, fakePort, loadedOf, resultOf, START } from '../testing/reportBuilder.ts';
import { renderPart } from '../testing/reportScreen.tsx';
import { AskPanel, useAsk } from './AskPanel.tsx';
import { Calculated } from './Calculated.tsx';
import { Header } from './Header.tsx';
import { changeDataset } from './model.ts';
import type { BuilderPort } from './port.ts';
import { Problems, tableOf, wordsOfFailure } from './Result.tsx';
import { addPlace, blocksFrom, ReportStage, type StageWords, treeOf } from './stage.ts';
import type { BuilderStore } from './store.ts';
import type { Checked, Report } from './types.ts';
import { Versions } from './Versions.tsx';
import { differing, partWords, wordsIn } from './words.ts';

const words: StageWords = {
  text: (key) => key,
  name: (type) => type,
  newText: () => 'New text',
  newTab: (n) => `Tab ${n}`,
  cannot: (type) => `no ${type}`,
  title: () => 'Orders',
};

function Panel({ port }: { readonly port: BuilderPort }) {
  return <AskPanel ask={useAsk(port)} open onClose={() => undefined} />;
}

describe("the server's words", () => {
  const filter = START.datasets[0] as unknown as { filter: { all: never[] } };
  const reading = [
    {
      key: 'orders',
      title: 'Orders',
      rows: [
        { kind: 'measure', text: 'Total of Amount', pointer: '/datasets/0/values/0' },
        { kind: 'period', text: 'Placed at this year', pointer: '/datasets/0/filter/all/0' },
      ],
    },
  ] as unknown as NonNullable<Checked['reading']>;

  it('are found by what they speak of, wherever it stands now', () => {
    const found = wordsIn(START, checkedOf(START, { reading }), 'orders');
    expect(found.entries.get('amount')).toBe('Total of Amount');
    const [condition] = filter.filter.all;
    expect(partWords(found, START.datasets[0] as never, condition as never)).toBe('Placed at this year');
  });

  it('of two versions show only the lines that differ', () => {
    const then = [{ ...reading[0], rows: [reading[0]?.rows[0]] }] as unknown as NonNullable<Checked['reading']>;
    expect(differing(reading, then)).toEqual({ only: [], gone: [{ dataset: 'Orders', text: 'Placed at this year' }] });
  });
});

describe('the result', () => {
  it('is one table of the open data set', () => {
    const given = tableOf({
      dataset: 'orders',
      definition: START,
      checked: checkedOf(START),
      result: resultOf(START, 'orders'),
      tookMs: 12,
    }) as { page: { datasets: unknown[]; layout: { nodes: { type: string }[] } } };
    expect(given.page.datasets).toHaveLength(1);
    expect(given.page.layout.nodes.map(({ type }) => type)).toEqual(['kn.pivot']);
  });

  it("says a failure in the server's words when there are any", () => {
    expect(wordsOfFailure({ detail: 'Too many at once' })).toBe('Too many at once');
    expect(wordsOfFailure(new Error('x'))).toBeUndefined();
  });
});

describe('the page as the stage sees it', () => {
  it('goes there and back as it was', () => {
    const blocks = checkedOf(START).blocks?.orders ?? [];
    expect(blocksFrom(treeOf(blocks as never))).toEqual(blocks);
  });

  it('takes a new block after the selected one, and inside a selected holder', async () => {
    const { store } = await renderPart(null);
    const stage = new ReportStage(store, words);
    const [first] = stage.definition.nodes;
    expect(addPlace(stage, 'kn.text')).toMatchObject({ parent: null, index: 1 });
    act(() => stage.select(first?.id ?? null));
    expect(addPlace(stage, 'kn.text')).toMatchObject({ parent: null, index: 1 });
    const section = stage.make('kn.section');
    act(() => stage.edit((tree) => ({ ...tree, nodes: [section as never, ...tree.nodes] })));
    act(() => stage.select(section?.id ?? null));
    expect(addPlace(stage, 'kn.text')).toMatchObject({ parent: section?.id });
    expect(store.automatic).toBe(false);
  });
});

describe('a calculated value (R15)', () => {
  it('is checked as part of the report, and stands after what it reads', async () => {
    vi.useFakeTimers();
    try {
      const check = vi.fn(fakePort().check);
      const { store } = await renderPart(<Calculated index={null} onClose={() => undefined} />, START, { check });
      // The editor is a chunk of its own.
      const input = await vi.waitFor(() => screen.getByRole('textbox', { name: /Expression/ }));
      check.mockClear();
      fireEvent.change(input, { target: { value: 'amount * 2' } });
      await act(() => vi.advanceTimersByTimeAsync(400));
      expect(check).toHaveBeenCalledTimes(1);
      fireEvent.click(screen.getByTestId('kn-report-builder-calculated-save'));
      expect((store.dataset as unknown as { values: unknown[] }).values[1]).toMatchObject({
        calc: { expression: 'amount * 2' },
      });
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('the header', () => {
  it('says what saving changes for others, and how many problems stand in the way', async () => {
    const problem = { code: 'X', severity: 'error', pointer: '/datasets/0/values/0', detail: 'No', hint: 'Fix' };
    const { store } = await renderPart(
      <Header
        mayAsk={false}
        onAsk={() => undefined}
        onVersions={() => undefined}
        data={null}
        layout={null}
        pdf={null}
        notice={null}
      />,
      START,
      {
        load: async () => loadedOf(START, { shared: true }),
        check: async (definition) => checkedOf(definition, { valid: false, problems: [problem] as never }),
      },
    );
    act(() => store.rename('Other'));
    expect(screen.getByText('Saving changes it for everyone who can open it.')).toBeInTheDocument();
    expect(screen.getByTestId('kn-report-builder-status')).toHaveTextContent('Unsaved changes');
    expect(screen.getByTestId('kn-report-builder-save')).toHaveTextContent('1 problem to fix');
  });

  it("says when it was saved in the person's own time zone", async () => {
    const at = async (timeZone: string): Promise<string | null> => {
      const { store, unmount } = await renderPart(
        <Header
          mayAsk={false}
          onAsk={() => undefined}
          onVersions={() => undefined}
          data={null}
          layout={null}
          pdf={null}
          notice={null}
        />,
        START,
        { load: async () => loadedOf(START) },
        { editing: { timeZone } as never },
      );
      act(() => store.rename('Other'));
      await act(() => store.save());
      const text = screen.getByTestId('kn-report-builder-status').textContent;
      unmount();
      return text;
    };
    expect(await at('UTC')).toBe('Saved 12:00 AM');
    expect(await at('Asia/Tokyo')).toBe('Saved 09:00 AM');
  });
});

describe('the earlier versions (R9)', () => {
  it('say what differs, and one put in is a step that undo takes back', async () => {
    const older = { ...START, datasets: [{ ...START.datasets[0], title: 'Was' }] } as unknown as Report;
    const port = fakePort({ version: async () => ({ title: 'Older', description: null, definition: older }) });
    const { store } = await renderPart(<Versions port={port} open onClose={() => undefined} />, START, {
      check: async (definition) => checkedOf(definition, { page: undefined as never }),
    });
    const [, first] = await screen.findAllByTestId('kn-report-builder-version');
    fireEvent.click(first as HTMLElement);
    expect(await screen.findByTestId('kn-report-builder-version-open')).toHaveTextContent('Older');
    fireEvent.click(screen.getByTestId('kn-report-builder-use-version'));
    expect(store.written).toMatchObject({ title: 'Older', definition: older });
    act(() => store.undo());
    expect(store.written?.title).toBe('Orders by region');
  });

  it("are the owner's alone", async () => {
    const port = fakePort({ versions: () => Promise.reject(new ApiError({ kind: 'http', status: 404 })) });
    await renderPart(<Versions port={port} open onClose={() => undefined} />);
    await waitFor(() => expect(screen.getByTestId('kn-report-builder-versions-panel')).toHaveTextContent(/owner/));
  });
});

describe('a way out of a stopped run (R19)', () => {
  const stops = [
    { dataset: 'orders', status: 'tooLarge', fixes: [{ label: 'Keep the top 100', patch: [] }] },
  ] as unknown as NonNullable<Checked['stops']>;
  const shown = async (status: 'ok' | 'tooLarge'): Promise<HTMLElement | null> => {
    const answer = resultOf(START, 'orders');
    const result = { ...answer, datasets: answer.datasets.map((one) => ({ ...one, status })) } as typeof answer;
    const { pass } = await renderPart(<Problems />, START, {
      check: async (report) => checkedOf(report, { stops }),
      preview: async () => result,
    });
    await pass(1000);
    return screen.queryByText('Keep the top 100');
  };

  it('is offered once a run stopped, not before', async () => {
    expect(await shown('ok')).toBeNull();
    expect(await shown('tooLarge')).not.toBeNull();
  });
});

describe('a change asked of the model (R5)', () => {
  const ask = async (store: BuilderStore, edit = false): Promise<void> => {
    fireEvent.change(await screen.findByTestId('kn-report-builder-question'), { target: { value: 'By month' } });
    await act(async () => {
      fireEvent.click(screen.getByTestId('kn-report-builder-ask-send'));
    });
    if (edit) act(() => store.edit((report) => changeDataset(report, 'orders', { title: 'Mine' })));
  };
  const made = { ...START, datasets: [{ ...START.datasets[0], title: 'By month' }] } as unknown as Report;
  const port = fakePort({
    draft: async (id) => ({ id, status: 'completed', question: 'By month', title: 'New', definition: made }),
  });

  it('comes in as one step', async () => {
    const { store } = await renderPart(<Panel port={port} />);
    await ask(store);
    await waitFor(() => expect(store.report).toEqual(made), { timeout: 4000 });
    expect(screen.getByTestId('kn-report-builder-asked').textContent).toContain('Undo takes it back.');
    act(() => store.undo());
    expect(store.report).toEqual(START);
  });

  it('waits when the report changed meanwhile', async () => {
    const { store } = await renderPart(<Panel port={port} />);
    await ask(store, true);
    fireEvent.click(await screen.findByTestId('kn-report-builder-ask-take', {}, { timeout: 4000 }));
    expect(store.report).toEqual(made);
  });
});
