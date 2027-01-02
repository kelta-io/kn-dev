/** A report's page through the committed core, the real `CoreView` and a fake server (kn-dev spec p11/02 R34–R39). */
import { act, fireEvent, screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { type CoreViewOptions, renderCoreView } from '../testing/coreView.tsx';
import { type FakeRequest, jsonResponse } from '../testing/fakeServer.ts';
import { FakeBlocks, sampleServer } from '../testing/harness.tsx';
import fixture from './conformance/kn.pivot.json' with { type: 'json' };
import filed from './conformance/kn.report-page.download.json' with { type: 'json' };
import summarized from './conformance/kn.report-page.summary.json' with { type: 'json' };
// The component loads these as lazy chunks: loaded here, a query's wait never spends its time on them.
import './Pivot.tsx';
import './ReportPage.tsx';

type Answer = { readonly input: { readonly result: { readonly body: Record<string, unknown> } } };
const answer = (step: number, of: { readonly steps: readonly unknown[] } = fixture): Record<string, unknown> =>
  (of.steps[step] as Answer).input.result.body;

const REPORT = answer(1);
const RUN = answer(2);
const DRILL = answer(5);

const options = (on: boolean) => ({
  data: { type: 'report-options', id: 'mine', attributes: { ask: on, summaries: on, home: true } },
});

function body(request: FakeRequest): { parameters?: Record<string, unknown>; mode?: string } {
  return (request.body as { data: { attributes: Record<string, unknown> } }).data.attributes;
}

async function open(over: (request: FakeRequest) => unknown = () => undefined, more: Partial<CoreViewOptions> = {}) {
  const routeQuery = vi.fn();
  const view = await renderCoreView({
    definition: { nodes: [] },
    target: { reportPage: { id: 'rpt1' }, query: {} },
    open: { area: 'app', page: true },
    manifest: fixture.manifest,
    ...more,
    host: { routeQuery, ...more.host } as never,
    wrap: (children) => <FakeBlocks server={sampleServer()}>{children}</FakeBlocks>,
    server: {
      collections: [],
      fieldTypes: [],
      intercept: (request) => {
        const other = over(request);
        if (other !== undefined) return jsonResponse(200, other);
        if (request.path === '/api/reports/rpt1') return jsonResponse(200, REPORT);
        if (request.path === '/api/report-options') return jsonResponse(200, options(false));
        if (request.path === '/api/report-drills') return jsonResponse(200, DRILL);
        if (request.path !== '/api/report-runs') return undefined;
        return request.method === 'POST' ? jsonResponse(201, RUN) : jsonResponse(200, { data: [] });
      },
    },
  });
  const runs = () => view.server.requests.filter((each) => each.method === 'POST' && each.path === '/api/report-runs');
  return { ...view, runs, routeQuery };
}

const wait = (ms: number): Promise<void> => act(() => new Promise<void>((resolve) => setTimeout(resolve, ms)));

describe('a report page', () => {
  it('draws every block from one run', async () => {
    const { runs } = await open();
    expect(screen.getByRole('heading', { level: 1 }).textContent).toBe('Sales by region');
    expect(runs()).toHaveLength(1);
    expect(screen.getByRole('grid', { name: 'Sales' })).toBeTruthy();
    expect(screen.getByTestId('view-node-tile').textContent).toContain('76');
    expect(screen.getAllByTestId('view-node-cross-line').length).toBeGreaterThan(0);
  });

  it('has no question and asks for no summary where both are off', async () => {
    const { runs } = await open();
    expect(screen.queryByTestId('kn-report-ask-block')).toBeNull();
    expect(screen.queryByTestId('kn-report-summary')).toBeNull();
    expect(JSON.stringify(runs()[0]?.body)).not.toContain('summary');
  });

  it('shows its figures, then the summary of them', async () => {
    const { runs, settle } = await open((request) => {
      if (request.path === '/api/report-options') return options(true);
      if (request.path === '/api/reports/rpt1') return answer(1, summarized);
      if (request.path === '/api/report-runs' && request.method === 'POST') return answer(4, summarized);
      return request.path === '/api/report-summaries/sum1' ? answer(7, summarized) : undefined;
    });
    await settle();
    expect(body(runs()[0] as FakeRequest)).toMatchObject({ summary: true });
    expect(screen.getByRole('grid', { name: 'Sales' })).toBeTruthy();
    expect(screen.getByTestId('kn-report-summary-text').textContent).toContain('76');
    expect(screen.getByTestId('kn-report-ask-input')).toBeTruthy();
  });

  it('runs once for several quick changes, with the last', async () => {
    const { runs, routeQuery, settle } = await open();
    const stage = within(screen.getByTestId('kn-report-parameters')).getByRole('combobox', { name: /Stage/ });
    fireEvent.change(stage, { target: { value: 'open' } });
    fireEvent.change(stage, { target: { value: 'won' } });
    await settle();
    expect(runs()).toHaveLength(1);
    await wait(400);
    await settle();
    expect(runs()).toHaveLength(2);
    expect(routeQuery).toHaveBeenLastCalledWith(expect.any(String), { 'p.stage': 'won' }, 'parameters');
    expect(body(runs()[1] as FakeRequest).parameters).toMatchObject({ stage: 'won' });
  });

  it('opens a figure’s records', async () => {
    const { server, settle } = await open();
    fireEvent.click(screen.getAllByTestId('kn-pivot-cell')[0] as HTMLElement);
    await settle();
    expect(server.requests.some((each) => each.path === '/api/report-drills')).toBe(true);
    expect(within(screen.getByTestId('kn-report-drill')).getAllByTestId('kn-report-drill-row')).toHaveLength(1);
  });

  it('says why a block stopped and can run it in the background', async () => {
    const stopped = structuredClone(RUN) as { included: { attributes: { datasets: unknown[] } }[] };
    const result = stopped.included[0];
    if (result !== undefined) result.attributes.datasets = [{ key: 'sales', kind: 'groups', status: 'timedOut' }];
    const { runs, settle } = await open((request) =>
      request.method === 'POST' && request.path === '/api/report-runs' ? stopped : undefined,
    );
    const block = screen.getByTestId('view-node-cross-stopped');
    fireEvent.click(within(block).getByRole('button'));
    await settle();
    expect(body(runs().at(-1) as FakeRequest).mode).toBe('background');
  });

  // Kn-dev spec p11/05 R27.
  it('asks for a file, waits for it and has the browser save it', async () => {
    const saveFile = vi.fn(() => Promise.resolve({ status: 200, headers: {} }));
    const file = (status: string, name?: string) => ({
      data: {
        type: 'report-files',
        id: 'rpf1',
        attributes: {
          format: 'pdf',
          status,
          emailMe: false,
          mailed: false,
          createdAt: '2026-03-31T12:00:00Z',
          expiresAt: '2026-04-01T12:00:00Z',
          ...(name === undefined ? {} : { name }),
        },
      },
    });
    const { server, settle } = await open(
      (request) => {
        if (request.path === '/api/report-files') return file('queued');
        return request.path === '/api/report-files/rpf1' ? file('completed', 'Sales 2026-03-31.pdf') : undefined;
      },
      { manifest: filed.manifest, context: { capabilities: ['save-files'] }, host: { saveFile } as never },
    );
    const user = userEvent.setup();
    await user.click(screen.getByTestId('kn-report-download'));
    await user.click(screen.getByTestId('kn-report-download-pdf'));
    await settle();
    const asked = server.requests.find((each) => each.method === 'POST' && each.path === '/api/report-files');
    expect(body(asked as FakeRequest)).toMatchObject({ format: 'pdf' });
    await wait(1_200);
    await settle();
    expect(saveFile).toHaveBeenCalledWith(
      expect.objectContaining({ path: '/api/report-files/rpf1/content', accept: 'application/pdf' }),
      expect.anything(),
    );
  });

  it('has no Download menu where the reader may not take reports away', async () => {
    await open(undefined, { context: { capabilities: ['save-files'] } });
    expect(screen.queryByTestId('kn-report-download')).toBeNull();
  });
});
