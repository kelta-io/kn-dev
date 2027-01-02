/** Reports on a page, a record and Home through the committed core and a fake server (kn-dev spec p11/07). */
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { RecordPageProvider } from '../record-page.tsx';
import { type CoreViewOptions, component, renderCoreView } from '../testing/coreView.tsx';
import { type FakeRequest, jsonResponse } from '../testing/fakeServer.ts';
import { FakeBlocks, sampleServer } from '../testing/harness.tsx';
import record from './conformance/kn.record-reports.json' with { type: 'json' };
import page from './conformance/kn.report-page.embed.json' with { type: 'json' };
// The registry loads these as lazy chunks: loaded here, a query's wait never spends its time on them.
import './EmbeddedReport.tsx';
import './HomeReports.tsx';
import './Pivot.tsx';
import './RecordReports.tsx';
import './Report.tsx';
import './ReportPage.tsx';

type Answer = { readonly input: { readonly result: { readonly body: Record<string, unknown> } } };
const answer = (of: { readonly steps: readonly unknown[] }, step: number): Record<string, unknown> =>
  (of.steps[step] as Answer).input.result.body;

const row = (id: string, name: string) => ({ type: 'reports', id, attributes: { name, displayName: `The ${name}` } });

async function open(
  over: Partial<CoreViewOptions>,
  answers: (request: FakeRequest) => unknown = () => undefined,
  tab?: string,
) {
  const view = await renderCoreView({
    definition: { nodes: [] },
    manifest: { ...record.manifest, routes: [...record.manifest.routes] },
    context: { capabilities: ['report-builder'] },
    ...over,
    wrap: (children) => (
      <FakeBlocks server={sampleServer()}>
        {tab === undefined ? children : <RecordPageProvider tab={tab}>{children}</RecordPageProvider>}
      </FakeBlocks>
    ),
    server: {
      collections: [],
      fieldTypes: [],
      intercept: (request) => {
        const own = answers(request);
        if (own !== undefined) return jsonResponse(200, own);
        if (request.path.startsWith('/api/reports/')) return jsonResponse(200, answer(page, 1));
        if (request.path === '/api/report-runs') return jsonResponse(200, answer(page, 2));
        return undefined;
      },
    },
  });
  const of = (method: string, path: string) =>
    view.server.requests.filter((each) => each.method === method && each.path === path);
  return { ...view, of };
}

/** The report's page, which takes a record as its parameter `item`. */
function takesItem(): unknown {
  const body = structuredClone(answer(page, 1)) as { data: { attributes: { page: { parameters: unknown[] } } } };
  const item = {
    key: 'item',
    label: 'Item',
    type: 'reference',
    collection: 'items',
    multiple: false,
    required: false,
    default: null,
  };
  body.data.attributes.page.parameters = [item];
  return body;
}

describe('a report on another page', () => {
  it('is found with the others in one read, and runs once', async () => {
    const report = (id: string, name: string) =>
      component(
        id,
        'kn.section',
        {},
        { slots: { children: [component(`${id}-report`, 'kn.report', { report: name })] } },
      );
    const { of } = await open({ definition: { nodes: [report('one', 'sales'), report('two', 'gone')] } }, (request) =>
      request.path === '/api/reports' ? { data: [row('rpt1', 'sales')] } : undefined,
    );
    const region = await screen.findByRole('region', { name: 'The sales' });
    await waitFor(() => expect(within(region).getByTestId('view-node-tile').textContent).toContain('76'));
    expect(of('GET', '/api/reports')).toHaveLength(1);
    expect(of('POST', '/api/report-runs')).toHaveLength(1);
    expect(JSON.stringify(of('POST', '/api/report-runs')[0]?.body)).toContain('"maxAgeSeconds":900');
    expect(screen.queryByTestId('view-node-two')).toBeNull();
  });
});

describe('the reports of a record', () => {
  const asRecord = (request: FakeRequest): unknown => {
    if (request.path === '/api/reports/b') return takesItem();
    if (request.path === '/api/collection-definitions/items') return answer(record, 1);
    if (request.path === '/api/field-types') return answer(record, 2);
    if (request.path === '/api/items/r1') return answer(record, 3);
    if (request.path === '/api/reports') return answer(record, 4);
    if (request.path === '/api/report-options') {
      return { data: { type: 'report-options', id: 'mine', attributes: { ask: false, home: true } } };
    }
    return undefined;
  };
  const target = { recordPage: { collection: 'items' }, params: { collection: 'items', id: 'r1' } } as never;

  it('are the last tab, and run nothing before it is opened', async () => {
    const { of } = await open({ target }, asRecord);
    await waitFor(() => expect(screen.getAllByRole('tab')).toHaveLength(3));
    const tabs = screen.getAllByRole('tab');
    expect(tabs[0]).toHaveAttribute('aria-selected', 'true');
    expect(tabs.at(-1)).toHaveTextContent('blocks.recordReports.title');
    expect(of('POST', '/api/report-runs')).toHaveLength(0);
    expect(of('GET', '/api/report-options')).toHaveLength(0);
  });

  it('open at once when the address names their tab', async () => {
    const { of } = await open({ target }, asRecord, 'reports');
    await waitFor(() => expect(of('POST', '/api/report-runs')).toHaveLength(1));
    expect(screen.getByRole('tab', { selected: true })).toHaveTextContent('blocks.recordReports.title');
    expect(JSON.stringify(of('POST', '/api/report-runs')[0]?.body)).toContain('"item":"r1"');
    expect(screen.getByRole('list', { name: 'blocks.recordReports.more' })).toHaveTextContent('Aging');
  });
});

describe("a person's reports on Home", () => {
  it('draws the stored ones, and keeps what is removed', async () => {
    let stored: unknown = [{ report: 'rpt1', parameters: {} }];
    const { of } = await open({ definition: { nodes: [component('home', 'kn.home-reports')] } }, (request) => {
      if (request.path === '/api/me/setting-values') {
        if (request.method !== 'GET') return { data: {} };
        return {
          data: [
            { type: 'setting-values', id: 'v1', attributes: { key: 'ui.home.reports', value: stored, scope: 'user' } },
          ],
        };
      }
      if (request.path.startsWith('/api/me/setting-values/')) {
        stored = [];
        return { data: {} };
      }
      return request.path === '/api/reports' ? { data: [row('rpt1', 'sales')] } : undefined;
    });
    const card = await screen.findByRole('region', { name: 'The sales' });
    await waitFor(() => expect(within(card).getByTestId('view-node-tile').textContent).toContain('76'));
    expect(of('GET', '/api/reports')).toHaveLength(1);
    const { default: userEvent } = await import('@testing-library/user-event');
    const user = userEvent.setup();
    await user.click(within(card).getByTestId('kn-home-reports-menu'));
    await user.click(await screen.findByTestId('kn-home-reports-menu-remove'));
    await waitFor(() => expect(stored).toEqual([]));
    expect(screen.queryByTestId('kn-home-reports-card')).toBeNull();
    expect(screen.getByTestId('kn-home-reports-add')).toHaveFocus();
  });
});
