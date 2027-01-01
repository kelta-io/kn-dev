/** A report on another page, on a record and on Home, over the core's models (kn-dev spec p11/07 R1–R10). */
import type { RenderModelHomeReports, RenderModelRecordReports, RenderModelReport } from '@kn/protocol';
import type { OpenTarget } from '@kn/ui-core';
import { act, fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { type ReactNode, useState } from 'react';
import { beforeAll, describe, expect, it, vi } from 'vitest';
import { EmbeddedCore } from '../testing/embedded.tsx';
import { renderBlock } from '../testing/render.tsx';
import { fixtureNode } from '../testing/reportFixture.ts';
import { loadTestCore } from '../testing/testCore.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import home from './conformance/kn.home-reports.json' with { type: 'json' };
import record from './conformance/kn.record-reports.json' with { type: 'json' };
import report from './conformance/kn.report.json' with { type: 'json' };
import card from './conformance/kn.report-page.card.json' with { type: 'json' };
import embed from './conformance/kn.report-page.embed.json' with { type: 'json' };
// The component loads these as lazy chunks: loaded here, a query's wait never spends its time on them.
import './EmbeddedReport.tsx';
import './Pivot.tsx';
import './ReportPage.tsx';
import { HomeReportsNode } from './HomeReports.tsx';
import { RecordReportsNode } from './RecordReports.tsx';
import { ReportNode } from './Report.tsx';

beforeAll(async () => {
  await loadTestCore();
});

const GONE = {
  steps: [
    {
      expect: {
        patches: [
          {
            session: 's1',
            generation: '1',
            view: { name: null, contentHash: null },
            ops: [
              {
                op: 'replace',
                id: '$root',
                node: {
                  id: '$root',
                  kind: 'root',
                  status: 'error',
                  testId: 'view-runtime',
                  error: { code: 'VIEW_NOT_FOUND', retryable: false },
                  slots: { children: [] },
                },
              },
            ],
          },
        ],
      },
    },
  ],
};

interface Given {
  readonly fixture?: unknown;
  readonly steps?: number;
}

function draw<Model>(
  Node: (props: ViewComponentProps<Model>) => ReactNode,
  model: Model,
  { fixture = embed, steps = 3 }: Given = {},
) {
  const dispatch = vi.fn();
  const opened: OpenTarget[] = [];
  const events: unknown[] = [];
  let set: (next: Model) => void = () => {};
  function Held(): ReactNode {
    const [held, setHeld] = useState(model);
    set = setHeld;
    const node = { testId: 'view-node-n', nodeId: 'n', props: {}, slots: {}, slotIds: {}, on: {}, pending: false };
    return <Node {...{ ...node, dispatch, model: held }} />;
  }
  const view = renderBlock(
    <EmbeddedCore fixture={fixture} steps={steps} opened={opened} events={events}>
      <Held />
    </EmbeddedCore>,
  );
  return { ...view, dispatch, opened, events, change: (next: Model) => act(() => set(next)) };
}

const reportModel = (steps?: number) => fixtureNode(report, 'report-0', steps).model as RenderModelReport;
const recordModel = (steps?: number) => fixtureNode(record, 'record-reports', steps).model as RenderModelRecordReports;
const homeModel = (steps: number) => fixtureNode(home, 'home', steps).model as RenderModelHomeReports;

describe('kn.report', () => {
  it('is a region named by the report, with its blocks, when it was built and the way to its page', async () => {
    const { opened } = draw(ReportNode, reportModel());
    const region = await screen.findByRole('region', { name: 'Title of sales' });
    expect(await within(region).findByTestId('view-node-tile')).toBeTruthy();
    expect(opened).toEqual([
      { reportPage: { embed: { id: 'rpt1', maxAgeSeconds: 900, parameters: { stage: 'won' } } } },
    ]);
    const line = within(region).getByTestId('kn-report-embed-line');
    expect(line).toHaveTextContent('blocks.report.embed.updated');
    expect(line).toHaveTextContent('blocks.report.hidden.columns');
    expect(within(region).getByTestId('kn-report-embed-open').getAttribute('href')).toContain('core.app.report');
    // No head and no menu of its own, and nothing announced.
    expect(screen.queryByRole('heading', { level: 1 })).toBeNull();
    expect(screen.queryByTestId('kn-report-action')).toBeNull();
    expect(within(region).queryByRole('status')).toBeNull();
  });

  it('draws nothing while hidden, nor for a report that is gone', async () => {
    draw(ReportNode, { status: 'hidden' } as RenderModelReport);
    expect(screen.queryByTestId('kn-report')).toBeNull();
    expect(screen.queryByTestId('kn-report-embed-loading')).toBeNull();
  });

  it('goes with its heading when the reader may not open it', async () => {
    draw(ReportNode, reportModel(), { fixture: GONE });
    await waitFor(() => expect(screen.queryByTestId('kn-report')).toBeNull());
    expect(screen.queryByText('Title of sales')).toBeNull();
  });

  it('says a run that failed, with Try again', async () => {
    const { events } = draw(ReportNode, reportModel(), { steps: 5 });
    const notice = await screen.findByRole('alert');
    fireEvent.click(within(notice).getByRole('button', { name: 'blocks.report.again' }));
    expect(events).toEqual([['report-page', 'notice', { key: 'run' }]]);
  });

  it('offers to read again what could not be read', () => {
    const { dispatch } = draw(ReportNode, { status: 'error', errorText: 'No.', retryLabel: 'Again' } as never);
    fireEvent.click(screen.getByRole('button', { name: 'Again' }));
    expect(dispatch).toHaveBeenCalledWith('$retry');
  });

  it('opens only when it comes near the screen', async () => {
    let seen: (entries: { isIntersecting: boolean }[]) => void = () => {};
    const disconnect = vi.fn();
    vi.stubGlobal(
      'IntersectionObserver',
      class {
        constructor(listener: typeof seen) {
          seen = listener;
        }
        observe(): void {}
        disconnect = disconnect;
      },
    );
    try {
      const { opened } = draw(ReportNode, reportModel());
      act(() => seen([{ isIntersecting: false }]));
      expect(opened).toHaveLength(0);
      expect(screen.getByTestId('kn-report-embed-loading')).toBeTruthy();
      act(() => seen([{ isIntersecting: true }]));
      await waitFor(() => expect(opened).toHaveLength(1));
      expect(disconnect).toHaveBeenCalled();
    } finally {
      vi.unstubAllGlobals();
    }
  });
});

describe('kn.record-reports', () => {
  it('draws the report with its inputs, then the others with the record in their address', async () => {
    const { dispatch } = draw(RecordReportsNode, recordModel());
    expect(await screen.findByRole('region', { name: 'Bookings' })).toBeTruthy();
    expect(await screen.findByTestId('kn-report-parameters')).toBeTruthy();
    const others = screen.getByRole('list', { name: 'blocks.recordReports.more' });
    expect(within(others).getByRole('link', { name: 'Aging' }).getAttribute('href')).toContain('p.item=r1');
    expect(others).toHaveTextContent('Ada');
    expect(dispatch.mock.calls).toEqual([['open']]);
  });

  it('asks about the collection', async () => {
    const { dispatch } = draw(RecordReportsNode, recordModel());
    const input = screen.getByTestId('kn-report-ask-input');
    expect(input).toHaveValue('How many were late?');
    fireEvent.keyDown(input, { key: 'Enter' });
    expect(dispatch).toHaveBeenLastCalledWith('ask');
  });

  it('draws nothing and asks nothing while hidden', () => {
    const { dispatch } = draw(RecordReportsNode, { status: 'hidden' } as RenderModelRecordReports);
    expect(screen.queryByTestId('kn-record-reports')).toBeNull();
    expect(dispatch).not.toHaveBeenCalled();
  });
});

describe('kn.home-reports', () => {
  const given = { fixture: card, steps: 3 };
  const user = userEvent.setup();

  async function pick(index: number, key: string): Promise<void> {
    await user.click(screen.getAllByTestId('kn-home-reports-menu')[index] as HTMLElement);
    await user.click(await screen.findByTestId(`kn-home-reports-menu-${key}`));
  }

  it('draws a card for each report, and says which is gone', async () => {
    const { opened } = draw(HomeReportsNode, homeModel(3), given);
    expect(await screen.findByRole('region', { name: 'Aging' })).toBeTruthy();
    await waitFor(() => expect(opened).toHaveLength(2));
    const lost = screen.getByRole('region', { name: 'blocks.homeReports.gone' });
    await user.click(within(lost).getByTestId('kn-home-reports-menu'));
    expect((await screen.findAllByRole('menuitem')).map((item) => item.textContent)).toEqual([
      'blocks.homeReports.remove',
    ]);
  });

  it('opens with its values, and refreshes', async () => {
    const { navigate, dispatch } = draw(HomeReportsNode, homeModel(3), given);
    await pick(0, 'open');
    expect(navigate).toHaveBeenCalledWith('core.app.report', { id: 'rpt1' }, { query: { 'p.stage': 'won' } });
    await pick(0, 'refresh');
    expect(dispatch).toHaveBeenLastCalledWith('menu', {
      key: homeModel(3).cards?.[0]?.key,
      action: 'refresh',
    });
  });

  it('another generation is another session', async () => {
    const { opened, change } = draw(HomeReportsNode, homeModel(3), given);
    await waitFor(() => expect(opened).toHaveLength(2));
    change(homeModel(7));
    await waitFor(() => expect(opened).toHaveLength(3));
    expect(JSON.stringify(opened[2])).not.toContain('maxAgeSeconds');
  });

  it('a move keeps the focus on the card and says its place', async () => {
    const { dispatch, change } = draw(HomeReportsNode, homeModel(3), given);
    await pick(2, 'moveUp');
    expect(dispatch).toHaveBeenLastCalledWith('menu', { key: homeModel(3).cards?.[2]?.key, action: 'moveUp' });
    change(homeModel(4));
    await waitFor(() => expect(screen.getAllByTestId('kn-home-reports-menu')[1]).toHaveFocus());
    expect(screen.getByTestId('kn-home-reports-announce')).toHaveTextContent('blocks.homeReports.moved');
  });

  it('a removal gives the focus to the card beside it', async () => {
    const { change } = draw(HomeReportsNode, homeModel(10), given);
    await pick(2, 'remove');
    change(homeModel(13));
    await waitFor(() => expect(screen.getAllByTestId('kn-home-reports-menu')[2]).toHaveFocus());
  });

  it('adds from a list that can be searched', async () => {
    const { dispatch, change } = draw(HomeReportsNode, homeModel(3), given);
    await user.click(screen.getByTestId('kn-home-reports-add'));
    expect(dispatch).toHaveBeenLastCalledWith('add');
    change(homeModel(9));
    const picker = within(await screen.findByTestId('kn-home-reports-picker'));
    fireEvent.change(picker.getByTestId('kn-home-reports-search'), { target: { value: 'cal' } });
    expect(dispatch).toHaveBeenLastCalledWith('search', { text: 'cal' });
    await user.click(picker.getByRole('button', { name: /Calls/ }));
    expect(dispatch).toHaveBeenLastCalledWith('choose', { key: 'c' });
    fireEvent.keyDown(screen.getByTestId('kn-home-reports-picker'), { key: 'Escape' });
    expect(dispatch).toHaveBeenLastCalledWith('close');
  });

  it('says why no more can be added', async () => {
    const full = { ...homeModel(3), add: { label: 'Add a report', disabled: 'Six at most.' } };
    const { dispatch } = draw(HomeReportsNode, full as RenderModelHomeReports, given);
    const add = screen.getByTestId('kn-home-reports-add');
    expect(add).toHaveAttribute('aria-disabled', 'true');
    expect(add).toHaveAccessibleDescription('Six at most.');
    fireEvent.click(add);
    expect(dispatch).not.toHaveBeenCalled();
  });

  it('a card whose report was unshared meanwhile keeps only Remove', async () => {
    draw(HomeReportsNode, homeModel(3), { fixture: GONE });
    await waitFor(() => expect(screen.getAllByTestId('kn-home-reports-gone')).toHaveLength(3));
    await user.click(screen.getAllByTestId('kn-home-reports-menu')[0] as HTMLElement);
    expect(await screen.findAllByRole('menuitem')).toHaveLength(1);
  });
});
