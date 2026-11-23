// The components against a fake module route (kn-dev spec p5/17 C26, p5/18 C15, C16): rows, the
// empty and unavailable answers, the URL keys, links only from validated ids, and every value
// rendered as text.
import { readdirSync, readFileSync } from 'node:fs';
import { join } from 'node:path';
import type { ModuleRouteRequest } from '@kn/sdk';
import type { ModuleComponentProps } from '@kn/shell-api';
import { act, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { beforeEach, describe, expect, it, vi } from 'vitest';

const routes = vi.hoisted(() => ({
  answer: (_request: ModuleRouteRequest): { status: number; body: unknown } => ({ status: 200, body: { data: [] } }),
  calls: [] as ModuleRouteRequest[],
  navigated: [] as Array<[string, unknown]>,
  navigatedOptions: [] as unknown[],
}));

// One client for every render, as the shell's `ApiProvider` gives.
const client = vi.hoisted(() => ({
  slug: 'acme',
  moduleRoute: async (request: ModuleRouteRequest) => {
    routes.calls.push(request);
    const { status, body } = routes.answer(request);
    return {
      status,
      headers: new Headers({ 'content-type': 'application/vnd.api+json' }),
      body: new TextEncoder().encode(JSON.stringify(body)).buffer,
      requestId: null,
    };
  },
}));

vi.mock('@kn/sdk/react', () => ({ useApi: () => client }));

vi.mock('@kn/shell-api', () => ({
  useNavigation: () => ({
    navigate: (route: string, params: unknown, options?: unknown) => {
      routes.navigated.push([route, params]);
      routes.navigatedOptions.push(options);
    },
    href: (route: string, params: { traceId: string }) => `/acme/m/${route}/${params.traceId}`,
    has: () => true,
  }),
  registerComponent: (key: string, value: unknown) => ({ key, kind: 'block', value }),
}));

const { RequestList } = await import('./RequestList.tsx');
const { LogList } = await import('./LogList.tsx');
const { RequestDetail } = await import('./RequestDetail.tsx');
const { MetricRange } = await import('./MetricRange.tsx');
const { MetricSummary } = await import('./MetricSummary.tsx');
const { MetricChart } = await import('./MetricChart.tsx');
const { EndpointTable } = await import('./EndpointTable.tsx');
const { requestsQuery } = await import('./metrics.ts');

const TRACE = '4bf92f3577b34da6a3ce929d0e0e4736';
const HOSTILE = '/acme/<img src=x onerror=alert(1)>';

const props = (values: Record<string, unknown> = {}): ModuleComponentProps => ({
  testId: 'view-node-main',
  nodeId: 'main',
  storageKey: 'k',
  props: values,
  slots: {},
  on: {},
  pending: false,
});

const request = (id: string, path: string, trace = TRACE) => ({
  type: 'requests',
  id,
  attributes: {
    traceId: trace,
    spanId: id,
    requestId: 'r1',
    startedAt: '2026-11-17T12:00:00.000Z',
    durationMs: 12.5,
    method: 'GET',
    path,
    route: 'core.api.records',
    status: 200,
    user: null,
  },
});

beforeEach(() => {
  routes.calls = [];
  routes.navigated = [];
  routes.navigatedOptions = [];
  routes.answer = () => ({ status: 200, body: { data: [], meta: { sampleRatio: 1 } } });
  window.history.replaceState(null, '', '/acme/m/kn-observability/requests');
});

describe('request list', () => {
  it('lists rows as text and opens a request by route name', async () => {
    routes.answer = () => ({
      status: 200,
      body: { data: [request('00f067aa0ba902b7', HOSTILE)], meta: { sampleRatio: 0.25 } },
    });
    const { container } = render(<RequestList {...props()} />);
    const row = await screen.findByTestId('kn-observability-request-row');
    expect(row).toHaveTextContent(HOSTILE);
    expect(container.querySelector('img')).toBeNull();
    expect(screen.getByTestId('kn-observability-sampled')).toBeInTheDocument();
    fireEvent.click(row);
    expect(routes.navigated).toEqual([['kn-observability.request', { traceId: TRACE }]]);
    const call = routes.calls[0];
    expect(call?.path).toBe('/acme/modules/kn-observability/requests');
    expect(call?.query?.map(([name]) => name)).toEqual(['filter[from]', 'filter[to]']);
  });

  it('keeps filters in the URL and sends them', async () => {
    render(<RequestList {...props()} />);
    await screen.findByTestId('kn-observability-empty');
    fireEvent.change(screen.getByLabelText('module.kn-observability.filter.method', { exact: false }), {
      target: { value: 'POST' },
    });
    await waitFor(() => expect(window.location.search).toContain('method=POST'));
    await waitFor(() => expect(routes.calls.at(-1)?.query).toContainEqual(['filter[method]', 'POST']));
  });

  it('takes route from the URL as filter[route] and offers _OTHER (spec p5/18 C16)', async () => {
    window.history.replaceState(null, '', '/acme/m/kn-observability/requests?route=core.api&method=_OTHER');
    render(<RequestList {...props()} />);
    await screen.findByTestId('kn-observability-empty');
    expect(routes.calls[0]?.query).toContainEqual(['filter[route]', 'core.api']);
    expect(routes.calls[0]?.query).toContainEqual(['filter[method]', '_OTHER']);
    const method = screen.getByLabelText('module.kn-observability.filter.method', { exact: false });
    expect(method).toHaveValue('_OTHER');
  });

  it('shows unavailable distinct from empty', async () => {
    routes.answer = () => ({ status: 424, body: { errors: [{ status: '424', code: 'TELEMETRY_UNAVAILABLE' }] } });
    render(<RequestList {...props()} />);
    expect(await screen.findByTestId('kn-observability-unavailable')).toBeInTheDocument();
    expect(screen.queryByTestId('kn-observability-empty')).toBeNull();
  });

  it('drops a row whose trace id is not one', async () => {
    routes.answer = () => ({ status: 200, body: { data: [request('00f067aa0ba902b7', '/x', 'javascript:alert(1)')] } });
    render(<RequestList {...props()} />);
    expect(await screen.findByTestId('kn-observability-empty')).toBeInTheDocument();
  });

  it('follows links.next', async () => {
    routes.answer = (call) => ({
      status: 200,
      body: {
        data: [
          request(call.query?.some(([n]) => n === 'page[cursor]') ? '0000000000000002' : '0000000000000001', '/a'),
        ],
        links: { next: '/acme/modules/kn-observability/requests?page%5Bcursor%5D=abc' },
      },
    });
    render(<RequestList {...props()} />);
    await screen.findByTestId('kn-observability-request-row');
    fireEvent.click(screen.getByText('module.kn-observability.next', { exact: false }));
    await waitFor(() => expect(routes.calls.at(-1)?.query).toEqual([['page[cursor]', 'abc']]));
  });
});

describe('log list', () => {
  const log = (id: string, trace: unknown) => ({
    type: 'logs',
    id,
    attributes: {
      timestamp: '2026-11-17T12:00:00.000000000Z',
      level: 'warn',
      service: 'kn-core',
      message: '<b>bold</b>',
      target: null,
      traceId: trace,
      spanId: null,
      attributes: { code: 'X' },
    },
  });

  it('links only a valid trace id and renders the message as text', async () => {
    routes.answer = () => ({ status: 200, body: { data: [log('1-a', TRACE), log('2-b', '"><script>')] } });
    const { container } = render(<LogList {...props()} />);
    const rows = await screen.findAllByTestId('kn-observability-log-row');
    expect(rows).toHaveLength(2);
    expect(container.querySelector('b')).toBeNull();
    const links = screen.getAllByTestId('kn-observability-trace-link');
    expect(links).toHaveLength(1);
    expect(links[0]).toHaveAttribute('href', `/acme/m/kn-observability.request/${TRACE}`);
    fireEvent.click(rows[0] as HTMLElement);
    expect(screen.getByText('code')).toBeInTheDocument();
  });

  it('debounces the text filter', async () => {
    vi.useFakeTimers();
    try {
      render(<LogList {...props()} />);
      await act(async () => {});
      const before = routes.calls.length;
      fireEvent.change(screen.getByLabelText('module.kn-observability.filter.q', { exact: false }), {
        target: { value: 'boom' },
      });
      await act(async () => {
        vi.advanceTimersByTime(399);
      });
      expect(routes.calls.length).toBe(before);
      await act(async () => {
        vi.advanceTimersByTime(1);
      });
      await act(async () => {});
      expect(routes.calls.at(-1)?.query).toContainEqual(['filter[q]', 'boom']);
    } finally {
      vi.useRealTimers();
    }
  });
});

describe('request detail', () => {
  it('shows not found for a 404 and for an invalid id', async () => {
    routes.answer = () => ({ status: 404, body: { errors: [{ status: '404', code: 'REQUEST_NOT_FOUND' }] } });
    render(<RequestDetail {...props({ traceId: TRACE })} />);
    expect(await screen.findByTestId('kn-observability-not-found')).toBeInTheDocument();
    render(<RequestDetail {...props({ traceId: '../etc' })} />);
    expect(await screen.findAllByTestId('kn-observability-not-found')).toHaveLength(2);
    expect(routes.calls).toHaveLength(1);
  });

  it('shows too large, not not found, for a 424 TELEMETRY_ANSWER_TOO_LARGE', async () => {
    routes.answer = () => ({
      status: 424,
      body: { errors: [{ status: '424', code: 'TELEMETRY_ANSWER_TOO_LARGE', meta: { backend: 'traces' } }] },
    });
    render(<RequestDetail {...props({ traceId: TRACE })} />);
    expect(await screen.findByTestId('kn-observability-too-large')).toHaveTextContent(
      'module.kn-observability.detail.too-large',
    );
    expect(screen.queryByTestId('kn-observability-not-found')).toBeNull();
  });

  it('lists the spans as a waterfall and the trace logs', async () => {
    routes.answer = (call) =>
      call.path.endsWith('/logs')
        ? { status: 200, body: { data: [] } }
        : {
            status: 200,
            body: {
              data: {
                type: 'traces',
                id: TRACE,
                attributes: {
                  entries: [{ ...request('00f067aa0ba902b7', HOSTILE).attributes, id: '00f067aa0ba902b7' }],
                  spans: [
                    {
                      spanId: '00f067aa0ba902b7',
                      parentSpanId: null,
                      name: 'edge.request',
                      service: 'kn-edge',
                      kind: 'server',
                      startedAt: '2026-11-17T12:00:00.000Z',
                      durationMs: 12.5,
                      status: 'ok',
                      attributes: {},
                    },
                    {
                      spanId: '00f067aa0ba902b8',
                      parentSpanId: '00f067aa0ba902b7',
                      name: 'records.list',
                      service: 'kn-core',
                      kind: 'internal',
                      startedAt: '2026-11-17T12:00:00.002Z',
                      durationMs: 5,
                      status: 'error',
                      attributes: { 'db.system': 'postgresql' },
                    },
                  ],
                },
              },
            },
          };
    render(<RequestDetail {...props({ traceId: TRACE.toUpperCase() })} />);
    const spans = await screen.findAllByTestId('kn-observability-span-row');
    expect(spans).toHaveLength(2);
    expect(spans[1]).toHaveAttribute('data-depth', '1');
    expect(screen.getByText(HOSTILE)).toBeInTheDocument();
    fireEvent.click(screen.getByText('module.kn-observability.tab.logs', { exact: false }));
    expect(await screen.findByTestId('kn-observability-empty')).toBeInTheDocument();
    expect(routes.calls.at(-1)?.query).toContainEqual(['filter[traceId]', TRACE]);
  });
});

const FROM = '2026-11-17T00:00:00Z';
const TO = '2026-11-18T12:00:00Z';
const UNAVAILABLE_424 = (code: string) => ({ status: 424, body: { errors: [{ status: '424', code }] } });

const summary = (requests = 120) => ({
  data: {
    type: 'metric-summaries',
    id: 'summary',
    attributes: {
      requests,
      clientErrors: 7,
      serverErrors: 3,
      errorRate: requests === 0 ? null : 0.0833,
      authFailures: 5,
      rateLimited: 1,
      latencyMs: { avg: 12.25, p50: 10, p95: 40.5, p99: null },
    },
  },
  meta: { sampleRatio: 1, from: FROM, to: TO },
});

const endpoint = (route: unknown, method: unknown, clientErrors = 0, serverErrors = 0) => ({
  type: 'metric-endpoints',
  id: `${String(method)} ${String(route ?? '-')}`,
  attributes: {
    route,
    method,
    requests: 50,
    clientErrors,
    serverErrors,
    errorRate: (clientErrors + serverErrors) / 50,
    statuses: {
      ...(clientErrors > 0 ? { '401': clientErrors } : {}),
      ...(serverErrors > 0 ? { '503': serverErrors } : {}),
    },
    latencyMs: { avg: 5, p50: 4, p95: 9, p99: 12 },
  },
});

const point = (at: string, value: number | null) => ({ at, value });

const metricsPage = (search = '') =>
  window.history.replaceState(null, '', `/acme/m/kn-observability/overview${search}`);

describe('metric range', () => {
  it('labels each preset with its key, presses the selected one and keeps it in the URL', async () => {
    metricsPage();
    render(<MetricRange {...props()} />);
    const day = screen.getByRole('button', { name: '24h' });
    expect(day).toHaveAttribute('aria-pressed', 'true');
    expect(screen.getByRole('button', { name: '30d' })).toHaveAttribute('aria-pressed', 'false');
    fireEvent.click(screen.getByRole('button', { name: '6h' }));
    await waitFor(() => expect(new URLSearchParams(window.location.search).get('range')).toBe('6h'));
    expect(screen.getByRole('button', { name: '6h' })).toHaveAttribute('aria-pressed', 'true');
    expect(day).toHaveAttribute('aria-pressed', 'false');
  });

  it('offers only the ranges its prop names and writes a non-default defaultRange', async () => {
    metricsPage();
    render(<MetricRange {...props({ ranges: ['1h', '7d', 'bogus'], defaultRange: '7d' })} />);
    expect(screen.queryByRole('button', { name: '24h' })).toBeNull();
    await waitFor(() => expect(new URLSearchParams(window.location.search).get('range')).toBe('7d'));
    expect(screen.getByRole('button', { name: '7d' })).toHaveAttribute('aria-pressed', 'true');
  });

  it('fills the route select from the endpoints, as text, and the method select with _OTHER', async () => {
    metricsPage();
    routes.answer = () => ({
      status: 200,
      body: {
        data: [endpoint('core.api', 'GET'), endpoint('<img src=x>', 'GET'), endpoint(null, '_OTHER')],
        meta: { total: 3, sampleRatio: 1 },
      },
    });
    const { container } = render(<MetricRange {...props()} />);
    const route = screen.getByLabelText('module.kn-observability.filter.route', { exact: false });
    await waitFor(() => expect(route.querySelectorAll('option')).toHaveLength(2));
    expect(container.querySelector('img')).toBeNull();
    const call = routes.calls[0];
    expect(call?.path).toBe('/acme/modules/kn-observability/metrics/endpoints');
    expect(call?.query).toContainEqual(['page[size]', '100']);
    fireEvent.change(route, { target: { value: 'core.api' } });
    fireEvent.change(screen.getByLabelText('module.kn-observability.filter.method', { exact: false }), {
      target: { value: '_OTHER' },
    });
    await waitFor(() => expect(window.location.search).toContain('route=core.api'));
    expect(window.location.search).toContain('method=_OTHER');
  });

  it("shows RANGE_TOO_LONG with the answer's maximum", async () => {
    metricsPage('?range=custom&from=2025-01-01T00:00:00Z&to=2026-11-18T00:00:00Z');
    routes.answer = () => ({
      status: 400,
      body: { errors: [{ status: '400', code: 'RANGE_TOO_LONG', meta: { maxHours: 720 } }] },
    });
    render(<MetricRange {...props()} />);
    const message = await screen.findByTestId('kn-observability-range-too-long');
    expect(message).toHaveTextContent('module.kn-observability.range.too-long');
    expect(routes.calls[0]?.query).toContainEqual(['filter[from]', '2025-01-01T00:00:00.000Z']);
  });

  it('refreshes every component of the page', async () => {
    metricsPage();
    routes.answer = (call) =>
      call.path.endsWith('/summary') ? { status: 200, body: summary() } : { status: 200, body: { data: [] } };
    render(
      <>
        <MetricRange {...props()} />
        <MetricSummary {...props()} />
      </>,
    );
    await screen.findAllByTestId('kn-observability-metric-tile');
    const before = routes.calls.filter((call) => call.path.endsWith('/summary')).length;
    fireEvent.click(screen.getByText('module.kn-observability.refresh', { exact: false }));
    await waitFor(() => expect(routes.calls.filter((call) => call.path.endsWith('/summary')).length).toBe(before + 1));
  });
});

describe('metric summary', () => {
  it('shows the tiles its prop names as text, with the URL filters', async () => {
    metricsPage('?range=6h&route=core.api&method=POST');
    routes.answer = () => ({ status: 200, body: summary() });
    render(<MetricSummary {...props({ tiles: ['requests', 'errorRate', 'p95', 'p99', 'nope'] })} />);
    const tiles = await screen.findAllByTestId('kn-observability-metric-tile');
    expect(tiles.map((tile) => tile.getAttribute('data-metric'))).toEqual(['requests', 'errorRate', 'p95', 'p99']);
    expect(tiles[0]).toHaveTextContent('120');
    expect(tiles[1]).toHaveTextContent('8.33 %');
    expect(tiles[2]).toHaveTextContent('40.5 ms');
    expect(tiles[3]).toHaveTextContent('—');
    const call = routes.calls[0];
    expect(call?.path).toBe('/acme/modules/kn-observability/metrics/summary');
    expect(call?.query).toContainEqual(['filter[route]', 'core.api']);
    expect(call?.query).toContainEqual(['filter[method]', 'POST']);
    const from = Date.parse(call?.query?.find(([n]) => n === 'filter[from]')?.[1] ?? '');
    const to = Date.parse(call?.query?.find(([n]) => n === 'filter[to]')?.[1] ?? '');
    expect(to - from).toBe(6 * 3_600_000);
  });

  it('defaults to 24 h and drops a URL route or method that is not one', async () => {
    metricsPage('?route=%22%7D&method=TRACE');
    routes.answer = () => ({ status: 200, body: summary() });
    render(<MetricSummary {...props()} />);
    expect(await screen.findAllByTestId('kn-observability-metric-tile')).toHaveLength(10);
    const query = routes.calls[0]?.query ?? [];
    expect(query.map(([name]) => name)).toEqual(['filter[from]', 'filter[to]']);
    const from = Date.parse(query[0]?.[1] ?? '');
    const to = Date.parse(query[1]?.[1] ?? '');
    expect(to - from).toBe(24 * 3_600_000);
  });

  it('shows empty with no requests and unavailable on any 424', async () => {
    metricsPage();
    routes.answer = () => ({ status: 200, body: summary(0) });
    render(<MetricSummary {...props()} />);
    expect(await screen.findByTestId('kn-observability-empty')).toBeInTheDocument();
    routes.answer = () => UNAVAILABLE_424('TELEMETRY_QUERY_FAILED');
    render(<MetricSummary {...props()} />);
    expect(await screen.findByTestId('kn-observability-unavailable')).toBeInTheDocument();
  });
});

describe('metric chart', () => {
  const latency = (quantile: string, values: Array<number | null>) => ({
    type: 'metric-series',
    id: `latency.${quantile}`,
    attributes: {
      metric: 'latency',
      quantile,
      unit: 'ms',
      stepSeconds: 60,
      points: values.map((value, i) => point(new Date(Date.UTC(2026, 10, 18, 12, i)).toISOString(), value)),
    },
  });

  it('draws one line per series with a gap at a null point, and a table of values', async () => {
    metricsPage();
    routes.answer = () => ({
      status: 200,
      body: { data: [latency('p50', [1, 2, null, 4, 5]), latency('p95', [3, 4, 5, 6, 7])], meta: { sampleRatio: 1 } },
    });
    const { container } = render(<MetricChart {...props({ metric: 'latency', quantiles: ['p50', 'p95'] })} />);
    const chart = await screen.findByTestId('kn-observability-metric-chart');
    expect(chart).toHaveAttribute('data-metric', 'latency');
    // p50 has two runs (the null splits it), p95 one.
    await waitFor(() => expect(container.querySelectorAll('svg path')).toHaveLength(3));
    expect(container.querySelector('svg')).toHaveAttribute('role', 'img');
    const rows = container.querySelectorAll('tbody tr');
    expect(rows).toHaveLength(5);
    expect(rows[2]).toHaveTextContent('—');
    expect(rows[0]).toHaveTextContent('1 ms');
    expect(container.querySelector('a, [href]')).toBeNull();
    expect(routes.calls[0]?.query).toContainEqual(['filter[metric]', 'latency']);
    expect(routes.calls[0]?.query).toContainEqual(['filter[quantile]', 'p50,p95']);
  });

  it('draws bars, and shows a series of another metric nowhere', async () => {
    metricsPage();
    routes.answer = () => ({
      status: 200,
      body: {
        data: [
          {
            type: 'metric-series',
            id: 'server-errors',
            attributes: {
              metric: 'server-errors',
              quantile: null,
              unit: 'count',
              stepSeconds: 300,
              points: [point(FROM, 2), point(TO, null)],
            },
          },
          latency('p99', [9]),
        ],
      },
    });
    const { container } = render(<MetricChart {...props({ metric: 'server-errors', kind: 'bar' })} />);
    await screen.findByTestId('kn-observability-metric-chart');
    await waitFor(() => expect(container.querySelectorAll('svg rect')).toHaveLength(1));
    expect(routes.calls[0]?.query).toContainEqual(['filter[metric]', 'server-errors']);
    expect(routes.calls[0]?.query?.some(([name]) => name === 'filter[quantile]')).toBe(false);
    expect(container.querySelectorAll('tbody tr')).toHaveLength(2);
  });

  it('shows the title as text and an unknown metric prop as requests', async () => {
    metricsPage();
    routes.answer = () => ({ status: 200, body: { data: [] } });
    const { container } = render(<MetricChart {...props({ metric: 'bogus', title: '<b>Requests</b>' })} />);
    const chart = await screen.findByTestId('kn-observability-metric-chart');
    expect(chart).toHaveAttribute('data-metric', 'requests');
    expect(chart).toHaveTextContent('<b>Requests</b>');
    expect(container.querySelector('b')).toBeNull();
    expect(await screen.findByTestId('kn-observability-empty')).toBeInTheDocument();
  });

  it('shows unavailable on a 424', async () => {
    metricsPage();
    routes.answer = () => UNAVAILABLE_424('TELEMETRY_UNAVAILABLE');
    render(<MetricChart {...props({ metric: 'requests' })} />);
    expect(await screen.findByTestId('kn-observability-unavailable')).toBeInTheDocument();
  });
});

describe('endpoint table', () => {
  it('lists valid rows as text and drops a row whose route or method is not one', async () => {
    metricsPage();
    routes.answer = () => ({
      status: 200,
      body: {
        data: [
          endpoint('core.api', 'GET', 2, 1),
          endpoint('"><script>', 'GET'),
          endpoint('core.auth', 'BREW'),
          endpoint(null, '_OTHER'),
        ],
        meta: { total: 9, sampleRatio: 1 },
      },
    });
    const { container } = render(<EndpointTable {...props({ columns: ['route', 'method', 'statuses', 'p95'] })} />);
    const rows = await screen.findAllByTestId('kn-observability-endpoint-row');
    expect(rows).toHaveLength(2);
    expect(rows[0]).toHaveTextContent('core.api');
    expect(rows[0]).toHaveTextContent('401: 2, 503: 1');
    expect(rows[0]).toHaveTextContent('9 ms');
    expect(rows[1]).toHaveTextContent('module.kn-observability.endpoints.no-route');
    expect(container.querySelector('script, a')).toBeNull();
    expect(container.querySelectorAll('th')).toHaveLength(4);
    const query = routes.calls[0]?.query;
    expect(query).toContainEqual(['sort', '-requests']);
    expect(query).toContainEqual(['page[size]', '20']);
    expect(query?.some(([name]) => name === 'filter[hasErrors]')).toBe(false);
  });

  it('sorts through the route by its own state, not the URL', async () => {
    metricsPage();
    routes.answer = () => ({ status: 200, body: { data: [endpoint('core.api', 'GET')], meta: { total: 1 } } });
    render(<EndpointTable {...props({ sort: '-p95', limit: 5 })} />);
    await screen.findByTestId('kn-observability-endpoint-row');
    expect(routes.calls.at(-1)?.query).toContainEqual(['sort', '-p95']);
    expect(routes.calls.at(-1)?.query).toContainEqual(['page[size]', '5']);
    fireEvent.click(screen.getByRole('button', { name: 'module.kn-observability.column.p95' }));
    await waitFor(() => expect(routes.calls.at(-1)?.query).toContainEqual(['sort', 'p95']));
    fireEvent.click(await screen.findByRole('button', { name: 'module.kn-observability.column.route' }));
    await waitFor(() => expect(routes.calls.at(-1)?.query).toContainEqual(['sort', 'route']));
    expect(window.location.search).toBe('');
  });

  it('opens the request log by route name with a checked query and the larger error class', async () => {
    metricsPage('?range=7d');
    routes.answer = () => ({
      status: 200,
      body: {
        data: [endpoint('core.api', 'POST', 4, 1), endpoint('core.auth', 'GET', 2, 2)],
        meta: { total: 2, sampleRatio: 1, from: FROM, to: TO },
      },
    });
    render(<EndpointTable {...props({ hasErrors: true, sort: '-errors' })} />);
    const rows = await screen.findAllByTestId('kn-observability-endpoint-row');
    expect(routes.calls[0]?.query).toContainEqual(['filter[hasErrors]', 'true']);
    fireEvent.click(rows[0] as HTMLElement);
    fireEvent.keyDown(rows[1] as HTMLElement, { key: 'Enter' });
    expect(routes.navigated.map(([route]) => route)).toEqual([
      'kn-observability.requests',
      'kn-observability.requests',
    ]);
    expect(routes.navigatedOptions[0]).toEqual({
      replace: false,
      query: {
        range: 'custom',
        // 36 h asked; the request log's link is at most 24 h before `to`.
        from: '2026-11-17T12:00:00.000Z',
        to: '2026-11-18T12:00:00.000Z',
        route: 'core.api',
        method: 'POST',
        status: '4xx',
      },
    });
    expect((routes.navigatedOptions[1] as { query: Record<string, string> }).query.status).toBe('5xx');
  });

  it('shows empty and unavailable', async () => {
    metricsPage();
    routes.answer = () => ({ status: 200, body: { data: [], meta: { total: 0 } } });
    render(<EndpointTable {...props()} />);
    expect(await screen.findByTestId('kn-observability-empty')).toBeInTheDocument();
    routes.answer = () => UNAVAILABLE_424('TELEMETRY_ANSWER_TOO_LARGE');
    render(<EndpointTable {...props()} />);
    expect(await screen.findByTestId('kn-observability-unavailable')).toBeInTheDocument();
  });

  it('builds a link without a status, and without a route for a row that has none', () => {
    const row = {
      id: '_OTHER -',
      route: null,
      method: '_OTHER' as const,
      requests: 1,
      clientErrors: 0,
      serverErrors: 0,
      errorRate: 0,
      statuses: [],
      latencyMs: { avg: 1, p50: 1, p95: 1, p99: 1 },
    };
    expect(requestsQuery(row, { from: '2026-11-18T11:00:00Z', to: TO }, false)).toEqual({
      range: 'custom',
      from: '2026-11-18T11:00:00.000Z',
      to: '2026-11-18T12:00:00.000Z',
      method: '_OTHER',
    });
    expect(requestsQuery({ ...row, method: 'TRACE' as never }, { from: undefined, to: TO }, false)).toBeUndefined();
    expect(requestsQuery({ ...row, route: 'a/b' }, { from: undefined, to: TO }, false)).toBeUndefined();
  });
});

/** The bundle's only non-platform packages: React, its types and the build and test tools. */
const ALLOWED_DEPENDENCIES = [
  '@testing-library/dom',
  '@testing-library/jest-dom',
  '@testing-library/react',
  '@types/node',
  '@types/react',
  '@types/react-dom',
  '@vitejs/plugin-react',
  'jsdom',
  'react',
  'react-dom',
  'typescript',
  'vite',
  'vitest',
];
const ALLOWED_IMPORTS = ['react', '@kn/sdk', '@kn/shell-api', '@kn/ui'];

describe('the bundle source', () => {
  it('never renders markup', () => {
    const dir = import.meta.dirname;
    for (const file of readdirSync(dir).filter((name) => /\.tsx?$/.test(name) && !name.includes('.test.'))) {
      const text = readFileSync(join(dir, file), 'utf8');
      expect(text, file).not.toMatch(
        /dangerouslySetInnerHTML|innerHTML|outerHTML|insertAdjacentHTML|DOMParser|createContextualFragment|document\.write/,
      );
      // No link from data inside a chart (spec p5/18 C15): the SVG has no href of any kind.
      expect(text, file).not.toMatch(/xlink:href|xlinkHref/);
    }
  });

  it('has no chart library (spec p5/18 C15)', () => {
    const manifest = JSON.parse(readFileSync(join(import.meta.dirname, '..', 'package.json'), 'utf8')) as {
      dependencies?: Record<string, string>;
      devDependencies?: Record<string, string>;
    };
    const names = [...Object.keys(manifest.dependencies ?? {}), ...Object.keys(manifest.devDependencies ?? {})];
    for (const name of names) {
      expect(name).not.toMatch(/chart|recharts|d3|plotly|echarts|highcharts|victory|nivo|visx|uplot|apexcharts/i);
    }
    expect(names.every((name) => name.startsWith('@kn/') || ALLOWED_DEPENDENCIES.includes(name))).toBe(true);
    // The bundle's sources import only React and the platform's shared packages.
    for (const file of readdirSync(import.meta.dirname).filter(
      (name) => /\.tsx?$/.test(name) && !name.includes('.test.'),
    )) {
      const text = readFileSync(join(import.meta.dirname, file), 'utf8');
      for (const [, from] of text.matchAll(/from '([^']+)'/g)) {
        expect(
          from?.startsWith('.') ||
            ALLOWED_IMPORTS.some((allowed) => from === allowed || from?.startsWith(`${allowed}/`)),
          `${file}: ${from}`,
        ).toBe(true);
      }
    }
  });
});
