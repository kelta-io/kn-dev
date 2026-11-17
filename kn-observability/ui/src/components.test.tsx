// The three components against a fake module route (kn-dev spec p5/17 C26): rows, the empty and
// unavailable answers, links only from validated ids, and every value rendered as text.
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
    navigate: (route: string, params: unknown) => routes.navigated.push([route, params]),
    href: (route: string, params: { traceId: string }) => `/acme/m/${route}/${params.traceId}`,
    has: () => true,
  }),
  registerComponent: (key: string, value: unknown) => ({ key, kind: 'block', value }),
}));

const { RequestList } = await import('./RequestList.tsx');
const { LogList } = await import('./LogList.tsx');
const { RequestDetail } = await import('./RequestDetail.tsx');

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

describe('the bundle source', () => {
  it('never renders markup', () => {
    const dir = import.meta.dirname;
    for (const file of readdirSync(dir).filter((name) => /\.tsx?$/.test(name) && !name.includes('.test.'))) {
      const text = readFileSync(join(dir, file), 'utf8');
      expect(text, file).not.toMatch(/dangerouslySetInnerHTML|innerHTML|outerHTML|insertAdjacentHTML|document\.write/);
    }
  });
});
