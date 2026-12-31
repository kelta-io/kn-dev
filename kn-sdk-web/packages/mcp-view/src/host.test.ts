/** The View's `Host` (kn-dev spec p8/08 R9, R11, R12). */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { type CoreEffect, execute, type HttpEffect } from '@kn/ui-core';
import { screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { viewNavigation } from './app.tsx';
import { type Bridge, BridgeError } from './bridge.ts';
import {
  createViewHost,
  guardBridge,
  openReads,
  RelayGate,
  relayFetch,
  VIEW_NOTIFICATIONS,
  VIEW_REQUESTS,
  type ViewLinks,
  workspaceUrl,
} from './host.ts';
import { fakeHost, mountView, node, relayed, settle, text, viewResult } from './testing.tsx';

function recording(answer: (method: string, params: unknown) => Promise<unknown> = () => Promise.resolve({})) {
  const requests: { method: string; params: unknown }[] = [];
  const notifications: { method: string; params: unknown }[] = [];
  const bridge: Bridge = {
    request: (method, params) => {
      requests.push({ method, params });
      return answer(method, params);
    },
    notify: (method, params) => notifications.push({ method, params }),
    on: () => () => {},
  };
  return { bridge, requests, notifications };
}

function ui() {
  return {
    toast: vi.fn(),
    confirm: vi.fn(() => Promise.resolve(true)),
    signedOut: vi.fn(),
    applyTheme: vi.fn(),
  };
}

function http(method: HttpEffect['method'], path: string, query: [string, string][] = [], body?: unknown): HttpEffect {
  const effect = { kind: 'http', id: 'e1', method, path, query, headers: {}, timeoutMs: 30000 };
  return (body === undefined ? effect : { ...effect, body }) as HttpEffect;
}

/** A report's run and an unsaved one's preview, as the core writes them (kn-dev spec p11/03 R8). */
const run = (attributes: Record<string, unknown> = {}) => ({
  data: {
    type: 'report-runs',
    attributes: { timeZone: 'UTC', mode: 'live', ...attributes },
    relationships: { report: { data: { type: 'reports', id: 'r1' } } },
  },
});
const preview = (attributes: Record<string, unknown> = {}) => ({
  data: { type: 'report-previews', attributes: { definition: { schemaVersion: 1 }, timeZone: 'UTC', ...attributes } },
});

const signal = () => new AbortController().signal;

const LINKS: ViewLinks = {
  workspace: { origin: 'https://kelta.example', slug: 'acme' },
  routes: [
    { name: 'core.app.record', path: '/app/o/:collection/:id' },
    { name: 'core.app.records', path: '/app/o/:collection' },
  ],
  openLinks: true,
};

/** Kn-dev spec p8/10 R18: the workspace links of an admin-written page. */
describe('workspace links', () => {
  it('navigate opens the workspace URL through ui/open-link', () => {
    const { bridge, requests } = recording();
    const host = createViewHost(bridge, ui(), LINKS);
    host.navigate('core.app.record', { collection: 'orders', id: 'r1' }, false);
    expect(requests).toEqual([
      { method: 'ui/open-link', params: { url: 'https://kelta.example/acme/app/o/orders/r1' } },
    ]);
    host.navigate('core.setup.home', {}, false);
    expect(requests).toHaveLength(1);
  });

  it('a param is encoded once', () => {
    expect(workspaceUrl(LINKS, 'core.app.record', { collection: 'orders', id: 'a/b c%' })).toBe(
      'https://kelta.example/acme/app/o/orders/a%2Fb%20c%25',
    );
  });

  it("a link's query joins the URL: a related list's show all keeps its filter (kn-dev spec p2/34 R9)", () => {
    const filter = '[{"field":"account","op":"eq","value":"a1"}]';
    expect(workspaceUrl(LINKS, 'core.app.records', { collection: 'contacts' }, { filter })).toBe(
      `https://kelta.example/acme/app/o/contacts?filter=${encodeURIComponent(filter)}`,
    );
    expect(workspaceUrl(LINKS, 'core.app.records', { collection: 'contacts' }, {})).toBe(
      'https://kelta.example/acme/app/o/contacts',
    );
    const opened: string[] = [];
    viewNavigation(LINKS, (url) => opened.push(url)).navigate(
      'core.app.records',
      { collection: 'contacts' },
      { query: { filter } },
    );
    expect(opened).toEqual([`https://kelta.example/acme/app/o/contacts?filter=${encodeURIComponent(filter)}`]);
  });

  it('an unfilled param opens nothing', () => {
    const { bridge, requests } = recording();
    const host = createViewHost(bridge, ui(), LINKS);
    host.navigate('core.app.record', { collection: 'orders' }, false);
    expect(workspaceUrl(LINKS, 'core.app.record', { collection: 'orders', id: 7 as unknown as string })).toBeNull();
    expect(requests).toHaveLength(0);
  });

  it('without openLinks a link is text', () => {
    const { bridge, requests } = recording();
    const host = createViewHost(bridge, ui(), { ...LINKS, openLinks: false });
    host.navigate('core.app.record', { collection: 'orders', id: 'r1' }, false);
    expect(requests).toHaveLength(0);
  });

  it('a read-only inert action reaches the frame', () => {
    const { bridge } = recording();
    const frame = { ...ui(), inert: vi.fn() };
    createViewHost(bridge, frame, LINKS).inert?.('s1', 'invoke');
    expect(frame.inert).toHaveBeenCalledWith('s1', 'invoke');
  });
});

/** Kn-dev spec p8/10 R17: the record blocks' own reads go through view_request. */
describe('relayFetch', () => {
  it('sends a workspace GET through view_request and refuses anything else', async () => {
    const { bridge, requests } = recording(() =>
      Promise.resolve({ structuredContent: { status: 200, headers: {}, body: { data: [] } } }),
    );
    const fetch = relayFetch(new RelayGate(bridge), 'acme');
    const answer = await fetch('https://kelta.example/acme/api/orders/r1/_history?page%5Bsize%5D=5');
    expect(answer.status).toBe(200);
    await expect(answer.json()).resolves.toEqual({ data: [] });
    expect(requests).toEqual([
      {
        method: 'tools/call',
        params: {
          name: 'view_request',
          arguments: { method: 'GET', path: '/api/orders/r1/_history', query: [['page[size]', '5']] },
        },
      },
    ]);
    const write = await fetch('https://kelta.example/acme/api/orders', { method: 'POST', body: '{}' });
    expect(write.status).toBe(403);
    expect(requests).toHaveLength(1);
  });
});

describe('the View host', () => {
  it('every Host member has its stated answer', async () => {
    const { bridge, requests } = recording();
    const frame = ui();
    const host = createViewHost(bridge, frame);
    expect(Object.keys(host).sort()).toEqual(
      [
        'applyTheme',
        'confirm',
        'http',
        'inert',
        'navigate',
        'openExternal',
        'pickFiles',
        'realtimeSend',
        'saveFile',
        'signedOut',
        'toast',
        'upload',
      ].sort(),
    );
    for (const absent of ['renderInk', 'scan', 'locate', 'recordAction', 'focus']) {
      expect(host).not.toHaveProperty(absent);
    }
    host.navigate('somewhere', {}, false);
    host.realtimeSend({ type: 'view.subscribe' });
    expect(requests).toHaveLength(0);
    host.openExternal('https://example.com/a', true, false);
    expect(requests).toEqual([{ method: 'ui/open-link', params: { url: 'https://example.com/a' } }]);
    host.toast('info', 'Saved');
    expect(frame.toast).toHaveBeenCalledWith('info', 'Saved');
    await expect(host.confirm({ title: 'Sure?' }, signal())).resolves.toBe(true);
    expect(frame.confirm).toHaveBeenCalled();
    host.signedOut();
    expect(frame.signedOut).toHaveBeenCalled();
    host.applyTheme?.({ mode: 'dark' });
    expect(frame.applyTheme).toHaveBeenCalledWith({ mode: 'dark' });
    await expect(host.upload?.('https://store.test/x', {}, new Blob(['x']), signal())).resolves.toEqual({
      failure: 'network',
    });
    await expect(host.pickFiles?.(undefined, true, signal())).resolves.toEqual([]);
    await expect(
      host.saveFile?.(
        { kind: 'files.save', id: 'e2', path: '/modules/ops/log', name: 'log', maxBytes: 10, timeoutMs: 10 },
        signal(),
      ),
    ).resolves.toEqual({ failure: 'network' });
    expect(requests).toHaveLength(1);
  });

  it('http becomes view_request', async () => {
    const { bridge, requests } = recording(() =>
      Promise.resolve({
        isError: false,
        structuredContent: {
          status: 200,
          headers: { ETag: '"a"', 'Content-Type': 'application/vnd.api+json', 'Set-Cookie': 'x' },
          body: { data: [] },
        },
      }),
    );
    const host = createViewHost(bridge, ui());
    const answer = await host.http(
      http('GET', '/api/jobs', [
        ['page[size]', '2'],
        ['sort', 'name'],
      ]),
      signal(),
    );
    expect(requests).toEqual([
      {
        method: 'tools/call',
        params: {
          name: 'view_request',
          arguments: {
            method: 'GET',
            path: '/api/jobs',
            query: [
              ['page[size]', '2'],
              ['sort', 'name'],
            ],
          },
        },
      },
    ]);
    expect(answer).toEqual({
      status: 200,
      headers: { ETag: '"a"', 'Content-Type': 'application/vnd.api+json' },
      body: { data: [] },
    });
    // No query, no member; a null body is an empty answer.
    const empty = recording(() => Promise.resolve({ structuredContent: { status: 204, headers: {}, body: null } }));
    const answered = await createViewHost(empty.bridge, ui()).http(http('GET', '/api/me/permissions'), signal());
    expect((empty.requests[0]?.params as { arguments?: unknown } | undefined)?.arguments).toEqual({
      method: 'GET',
      path: '/api/me/permissions',
    });
    expect(answered).toEqual({ status: 204, headers: {} });
  });

  it('a refusal is a 403 answer', async () => {
    const errors = [{ status: '403', code: 'VIEW_REQUEST_REFUSED', meta: { reason: 'not-in-catalog' } }];
    const { bridge } = recording(() => Promise.resolve({ isError: true, structuredContent: { status: 403, errors } }));
    const answer = await createViewHost(bridge, ui()).http(http('GET', '/api/secrets'), signal());
    expect(answer).toEqual({ status: 403, headers: {}, body: { errors } });
    const large = [{ status: '413', code: 'RESULT_TOO_LARGE', meta: { maxBytes: 10 } }];
    const tooLarge = recording(() =>
      Promise.resolve({ isError: true, structuredContent: { status: 413, errors: large } }),
    );
    await expect(createViewHost(tooLarge.bridge, ui()).http(http('GET', '/api/jobs'), signal())).resolves.toEqual({
      status: 413,
      headers: {},
      body: { errors: large },
    });
  });

  it('INVALID_ARGUMENT is a 400 answer', async () => {
    const errors = [{ status: '400', code: 'INVALID_ARGUMENT', source: { pointer: '/path' } }];
    const { bridge } = recording(() => Promise.resolve({ isError: true, structuredContent: { status: 400, errors } }));
    const answer = await createViewHost(bridge, ui()).http(http('GET', '/modules/ops/log'), signal());
    expect(answer).toEqual({ status: 400, headers: {}, body: { errors } });
  });

  it('a non-GET effect is answered 403 locally and never sent', async () => {
    const { bridge, requests } = recording();
    const host = createViewHost(bridge, ui());
    for (const method of ['POST', 'PATCH', 'DELETE'] as const) {
      const answer = (await host.http(http(method, '/api/me/setting-values'), signal())) as {
        status: number;
        body: { errors: { code: string; meta: { reason: string } }[] };
      };
      expect(answer.status).toBe(403);
      expect(answer.body.errors).toEqual([
        expect.objectContaining({ status: '403', code: 'VIEW_REQUEST_REFUSED', meta: { reason: 'write-tier' } }),
      ]);
    }
    expect(requests).toHaveLength(0);
  });

  it('a report runs through view_request', async () => {
    const { bridge, requests } = recording(() => Promise.resolve(relayed(201, { data: {} })));
    const host = createViewHost(bridge, ui());
    for (const [path, body] of [
      ['/api/report-runs', run({ parameters: { stage: 'won' }, datasets: ['deals'] })],
      ['/api/report-previews', preview()],
    ] as const) {
      requests.length = 0;
      await expect(host.http(http('POST', path, [], body), signal())).resolves.toMatchObject({ status: 201 });
      expect(requests).toEqual([
        { method: 'tools/call', params: { name: 'view_request', arguments: { method: 'POST', path, body } } },
      ]);
    }
    // One too large for the client is the core's 413, whose text the page shows.
    const large = [{ status: '413', code: 'RESULT_TOO_LARGE' }];
    const tooLarge = recording(() => Promise.resolve({ isError: true, structuredContent: { errors: large } }));
    await expect(
      createViewHost(tooLarge.bridge, ui()).http(http('POST', '/api/report-runs', [], run()), signal()),
    ).resolves.toMatchObject({ status: 413 });
  });

  it('a refused POST never leaves', async () => {
    // Kn-dev spec p11/03 R8: the method, the exact path, no query and a closed list of members.
    const { bridge, requests } = recording();
    const host = createViewHost(bridge, ui());
    const refused: readonly HttpEffect[] = [
      ...[
        '/api/report-drills',
        '/api/report-drivers',
        '/api/report-checks',
        '/api/report-registrations',
        '/api/report-runs/',
        '/api/report%2Druns',
        '/api/report-runs/r1',
        '/api/reports',
        '/api/orders',
      ].map((path) => http('POST', path, [], run())),
      http('POST', '/api/report-runs', [['include', 'report']], run()),
      http('PATCH', '/api/report-runs', [], run()),
      http('POST', '/api/report-runs'),
      http('POST', '/api/report-runs', [], 'text'),
      http('POST', '/api/report-runs', [], run({ mode: 'background' })),
      http('POST', '/api/report-runs', [], run({ summary: true })),
      http('POST', '/api/report-runs', [], run({ definition: {} })),
      http('POST', '/api/report-runs', [], { ...run(), included: [] }),
      http('POST', '/api/report-previews', [], preview({ summary: false })),
      http('POST', '/api/report-previews', [], run({ definition: {} })),
    ];
    for (const effect of refused) {
      const answer = (await host.http(effect, signal())) as { status: number };
      expect(answer.status, JSON.stringify(effect)).toBe(403);
    }
    // @kn/sdk's client in the View only reads.
    const answered = await relayFetch(new RelayGate(bridge), 'acme')('https://kelta.test/acme/api/report-runs', {
      method: 'POST',
      body: JSON.stringify(run()),
    });
    expect(answered.status).toBe(403);
    expect(requests).toHaveLength(0);
  });

  it('two runs join only when their documents are equal', async () => {
    const { bridge, requests } = recording(() => new Promise(() => {}));
    const gate = new RelayGate(bridge);
    for (const body of [run(), run(), run({ parameters: { stage: 'won' } })]) {
      void gate.relay(http('POST', '/api/report-runs', [], body), signal());
    }
    void gate.relay(http('GET', '/api/report-runs'), signal());
    expect(requests).toHaveLength(3);
  });

  it('a JSON-RPC error is failure network', async () => {
    const { bridge } = recording(() => Promise.reject(new BridgeError(-32601, 'refused')));
    await expect(createViewHost(bridge, ui()).http(http('GET', '/api/jobs'), signal())).resolves.toEqual({
      failure: 'network',
    });
    // A tool error the View has no status for did not arrive either.
    const other = recording(() =>
      Promise.resolve({
        isError: true,
        structuredContent: { status: 502, errors: [{ code: 'PLATFORM_UNAVAILABLE' }] },
      }),
    );
    await expect(createViewHost(other.bridge, ui()).http(http('GET', '/api/jobs'), signal())).resolves.toEqual({
      failure: 'network',
    });
    const late = recording(() =>
      Promise.resolve({ isError: true, structuredContent: { status: 504, errors: [{ code: 'PLATFORM_TIMEOUT' }] } }),
    );
    await expect(createViewHost(late.bridge, ui()).http(http('GET', '/api/jobs'), signal())).resolves.toEqual({
      failure: 'timeout',
    });
    // A malformed result is no answer.
    const odd = recording(() => Promise.resolve({ structuredContent: { status: 'ok' } }));
    await expect(createViewHost(odd.bridge, ui()).http(http('GET', '/api/jobs'), signal())).resolves.toEqual({
      failure: 'network',
    });
  });

  it('upload never falls back to fetch', async () => {
    const fetched = vi.spyOn(globalThis, 'fetch');
    const { bridge, requests } = recording();
    const host = createViewHost(bridge, ui());
    const upload = {
      kind: 'upload',
      id: 'e9',
      url: 'https://store.test/put',
      headers: { 'content-type': 'text/plain' },
      file: 'f1',
      timeoutMs: 1000,
    } as unknown as CoreEffect;
    const pending = execute(host, upload, signal());
    await expect(pending?.answer).resolves.toEqual({ failure: 'network' });
    expect(fetched).not.toHaveBeenCalled();
    expect(requests).toHaveLength(0);
  });

  it('the View never sends ui/message, ui/update-model-context or another tool', async () => {
    const { bridge, requests, notifications } = recording();
    const guarded = guardBridge(bridge);
    await expect(guarded.request('ui/message', { content: [] })).rejects.toThrow();
    await expect(guarded.request('ui/update-model-context', {})).rejects.toThrow();
    await expect(guarded.request('tools/call', { name: 'listRecords', arguments: {} })).rejects.toThrow();
    guarded.notify('ui/notifications/request-teardown', {});
    expect(requests).toHaveLength(0);
    expect(notifications).toHaveLength(0);

    // A whole View: open, read, refresh, a context change.
    const host = fakeHost(({ path }) => (path === '/api/jobs' ? relayed(200, { data: [], links: {} }) : relayed(404)));
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult({
        sources: { jobs: { kind: 'query', collection: 'jobs', pageSize: 2, select: ['name'] } },
        nodes: [
          node('table', 'kn.data-table', {
            source: 'jobs',
            columns: [{ label: 'Name', path: ['attributes', 'name'] }],
          }),
        ],
      }),
    );
    // The View draws once the core's WASM answers; a fixed number of rounds races it on a loaded runner.
    await userEvent.click(await screen.findByTestId('mcp-view-refresh'));
    await settle();
    host.emit('ui/notifications/host-context-changed', { theme: 'dark' });
    await settle();
    expect(host.relayed.length).toBeGreaterThan(0);
    for (const message of host.sent) {
      const allowed = message.kind === 'request' ? VIEW_REQUESTS : VIEW_NOTIFICATIONS;
      expect(allowed).toContain(message.method);
      if (message.method === 'tools/call') {
        expect(['view_request', 'view_open']).toContain((message.params as { name: string }).name);
      }
    }
  });

  it('a persisted accordion still draws when its preference write is refused', async () => {
    const host = fakeHost(({ path }) =>
      path === '/api/me/setting-values' ? relayed(200, { data: [], links: {} }) : relayed(404),
    );
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult({
        nodes: [
          node(
            'acc',
            'kn.accordion',
            { label: 'Sections', persist: true },
            {
              items: [
                node(
                  'one',
                  'kn.accordion-item',
                  { key: 'one', title: 'First' },
                  { children: [text('body', 'Inside')] },
                ),
              ],
            },
          ),
        ],
      }),
    );
    await settle();
    const trigger = await screen.findByTestId('kn-accordion-trigger');
    expect(trigger.getAttribute('aria-expanded')).toBe('false');
    await userEvent.click(trigger);
    await settle();
    // The preference read went through the relay; its write was answered 403 here and never sent.
    expect(host.relayed.map((call) => call.path)).toContain('/api/me/setting-values');
    expect(host.relayed.every((call) => call.method === 'GET')).toBe(true);
    expect(screen.getByTestId('kn-accordion-trigger').getAttribute('aria-expanded')).toBe('true');
    expect(screen.getByTestId('kn-accordion')).toBeInTheDocument();
    expect(screen.getByText('Inside')).toBeInTheDocument();
    expect(screen.queryByTestId('mcp-view-signed-out')).toBeNull();
  });

  it('refresh re-opens the session and nothing polls', async () => {
    const intervals = vi.spyOn(globalThis, 'setInterval');
    const host = fakeHost(({ path }) =>
      path === '/api/jobs'
        ? relayed(200, { data: [{ type: 'jobs', id: 'j1', attributes: { name: 'A' } }], links: {} })
        : relayed(404),
    );
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult({
        sources: { jobs: { kind: 'query', collection: 'jobs', pageSize: 2, select: ['name'] } },
        nodes: [
          node('table', 'kn.data-table', {
            source: 'jobs',
            columns: [{ label: 'Name', path: ['attributes', 'name'] }],
          }),
        ],
      }),
    );
    await settle();
    const reads = () => host.relayed.filter((call) => call.path === '/api/jobs').length;
    expect(reads()).toBe(1);
    await settle(40);
    expect(reads()).toBe(1);
    await userEvent.click(screen.getByTestId('mcp-view-refresh'));
    await settle();
    expect(reads()).toBe(2);
    expect(screen.getAllByTestId('view-node-table-table-row')).toHaveLength(1);
    await settle(40);
    expect(reads()).toBe(2);
    expect(intervals).not.toHaveBeenCalled();
  });

  it('a related list draws totals and no write control', async () => {
    // Kn-dev spec p8/15 R23, R26: the core's totals fixture answers the reads; the caller may
    // create, edit and delete lines, yet the read-only session draws no write affordance.
    const here = path.dirname(fileURLToPath(import.meta.url));
    const fixture = JSON.parse(
      readFileSync(
        path.resolve(here, '../../../../kn-protocol/ui/conformance/render/models/kn.related-list.totals.json'),
        'utf8',
      ),
    ) as {
      steps: {
        input: { kind: string; id?: string; result?: { status: number; body: unknown } };
        expect: { effects: { kind: string; id: string; path?: string; query?: [string, string][] }[] };
      }[];
    };
    const keyOf = (requestPath: string, query: readonly [string, string][] = []) =>
      `${requestPath}?${[...query]
        .map(([name, value]) => `${name}=${value}`)
        .sort()
        .join('&')}`;
    const effects = new Map<string, string>();
    const answers = new Map<string, unknown>();
    let definition: Record<string, unknown> = {};
    for (const step of fixture.steps) {
      const { input } = step;
      if (input.kind === 'answer' && input.id !== undefined && input.result?.status === 200) {
        const key = effects.get(input.id);
        if (key?.startsWith('/api/ui-views/') === true) {
          const body = input.result.body as { data: { attributes: { definition: Record<string, unknown> } } };
          definition = body.data.attributes.definition;
        } else if (key !== undefined) {
          answers.set(key, input.result.body);
        }
      }
      for (const effect of step.expect.effects) {
        if (effect.kind === 'http' && effect.path !== undefined)
          effects.set(effect.id, keyOf(effect.path, effect.query));
      }
    }
    const nodes = definition.nodes as { slots: { body: { props: Record<string, unknown> }[] } }[];
    const list = nodes[0]?.slots.body[0];
    if (list === undefined) throw new Error('the fixture has no related list');
    list.props = { ...list.props, edit: true, create: true, delete: true };
    const host = fakeHost(({ path: requestPath, query }) => {
      const answer = answers.get(keyOf(requestPath, query));
      return answer === undefined ? relayed(404) : relayed(200, answer);
    });
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult(
        { nodes: definition.nodes },
        {
          permissions: {
            data: {
              type: 'principal-permissions',
              id: 'u1',
              attributes: {
                systemPermissions: {},
                objectPermissions: {
                  orders: { canRead: true, canEdit: true },
                  'order-items': { canRead: true, canCreate: true, canEdit: true, canDelete: true },
                },
                fieldPermissions: { 'order-items': { cost: 'HIDDEN' } },
              },
            },
          },
        },
      ),
    );
    await settle(60);
    // The totals read went through the relay, as a GET like every other read.
    expect(host.relayed.some((call) => call.path === '/api/order-items/_aggregate')).toBe(true);
    expect(host.relayed.every((call) => call.method === 'GET')).toBe(true);
    const totals = await screen.findByTestId('related-totals');
    expect(totals.textContent).toContain('3 rows');
    // Nested rows draw; nothing writes.
    expect(screen.getAllByTestId(/^related-row-\d+$/).length).toBeGreaterThan(2);
    expect(screen.queryByTestId('related-add')).toBeNull();
    expect(screen.queryByTestId(/^related-row-menu-/)).toBeNull();
    expect(screen.queryByTestId('related-delete-confirm')).toBeNull();
    expect(document.querySelector('input, textarea, select, [draggable="true"]')).toBeNull();
  });

  it('a peek sends only GET', async () => {
    // Kn-dev spec p8/29 R9, R16: the core's fixture answers the reads. Opening a chip's peek asks
    // the core for the target (`peek {field}`), which is one `GET`; nothing writes or records.
    const here = path.dirname(fileURLToPath(import.meta.url));
    const fixture = JSON.parse(
      readFileSync(
        path.resolve(here, '../../../../kn-protocol/ui/conformance/render/models/kn.related-record.json'),
        'utf8',
      ),
    ) as {
      steps: {
        input: { kind: string; id?: string; result?: { status: number; body: unknown } };
        expect: { effects: { kind: string; id: string; path?: string; query?: [string, string][] }[] };
      }[];
    };
    const keyOf = (requestPath: string, query: readonly [string, string][] = []) =>
      `${requestPath}?${[...query]
        .map(([name, value]) => `${name}=${value}`)
        .sort()
        .join('&')}`;
    const effects = new Map<string, string>();
    const answers = new Map<string, unknown>();
    let definition: Record<string, unknown> = {};
    for (const step of fixture.steps) {
      const { input } = step;
      if (input.kind === 'answer' && input.id !== undefined && input.result?.status === 200) {
        const key = effects.get(input.id);
        if (key?.startsWith('/api/ui-views/') === true) {
          const body = input.result.body as { data: { attributes: { definition: Record<string, unknown> } } };
          definition = body.data.attributes.definition;
        } else if (key !== undefined) {
          answers.set(key, input.result.body);
        }
      }
      for (const effect of step.expect.effects) {
        if (effect.kind === 'http' && effect.path !== undefined)
          effects.set(effect.id, keyOf(effect.path, effect.query));
      }
    }
    const host = fakeHost(({ path: requestPath, query }) => {
      const answer = answers.get(keyOf(requestPath, query));
      return answer === undefined ? relayed(404) : relayed(200, answer);
    });
    await mountView(host);
    host.emit('ui/notifications/tool-result', viewResult({ nodes: definition.nodes }, {}));
    await settle(60);
    // The chip's target is not held: nothing has read it before the peek opens.
    const chip = await screen.findByTestId('related-record-chip');
    expect(host.relayed.some((call) => call.path === '/api/people/p3')).toBe(false);
    const link = chip.querySelector('a, [tabindex]');
    if (link === null) throw new Error('the chip has no focus target');
    await userEvent.setup().tab();
    (link as HTMLElement).focus();
    await settle(60);
    expect(host.relayed.some((call) => call.path === '/api/people/p3')).toBe(true);
    expect(host.relayed.every((call) => call.method === 'GET')).toBe(true);
    expect(await screen.findByRole('dialog')).toBeInTheDocument();
  });
  it('a read-only session has nothing to move', async () => {
    // Kn-dev spec p8/31 R20: the core's move fixture answers the reads; the View draws the bars with
    // no menu, drag or Undo, and nothing writes.
    const here = path.dirname(fileURLToPath(import.meta.url));
    const fixture = JSON.parse(
      readFileSync(
        path.resolve(here, '../../../../kn-protocol/ui/conformance/render/models/kn.interval-tree.move.json'),
        'utf8',
      ),
    ) as {
      steps: {
        input: { kind: string; id?: string; result?: { status: number; body: unknown } };
        expect: { effects: { kind: string; id: string; path?: string; query?: [string, string][] }[] };
      }[];
    };
    const keyOf = (requestPath: string, query: readonly [string, string][] = []) =>
      `${requestPath}?${[...query]
        .map(([name, value]) => `${name}=${value}`)
        .sort()
        .join('&')}`;
    const effects = new Map<string, string>();
    const answers = new Map<string, unknown>();
    let definition: Record<string, unknown> = {};
    for (const step of fixture.steps) {
      const { input } = step;
      if (input.kind === 'answer' && input.id !== undefined && input.result?.status === 200) {
        const key = effects.get(input.id);
        if (key?.startsWith('/api/ui-views/') === true) {
          const body = input.result.body as { data: { attributes: { definition: Record<string, unknown> } } };
          definition = body.data.attributes.definition;
        } else if (key !== undefined && !answers.has(key)) {
          answers.set(key, input.result.body);
        }
      }
      for (const effect of step.expect.effects) {
        if (effect.kind === 'http' && effect.path !== undefined)
          effects.set(effect.id, keyOf(effect.path, effect.query));
      }
    }
    const host = fakeHost(({ path: requestPath, query }) => {
      const answer = answers.get(keyOf(requestPath, query));
      return answer === undefined ? relayed(404) : relayed(200, answer);
    });
    await mountView(host);
    // A principal who may edit: it is the session that is read-only.
    const permissions = {
      data: {
        type: 'principal-permissions',
        id: 'u1',
        attributes: {
          systemPermissions: {},
          objectPermissions: { visits: { canRead: true, canEdit: true } },
          fieldPermissions: {},
        },
      },
    };
    host.emit('ui/notifications/tool-result', viewResult(definition, { permissions }));
    await settle(60);
    expect((await screen.findAllByTestId('view-node-board-tree-row')).length).toBeGreaterThan(0);
    expect(document.querySelector('[data-move-trigger], [data-draggable]')).toBeNull();
    expect(screen.queryByTestId('view-node-board-tree-undo')).toBeNull();
    expect(host.relayed.every((call) => call.method === 'GET')).toBe(true);
  });

  it('the record pager steps with GET only', async () => {
    // Kn-dev spec p8/30 R19: the View is read-only and pages freely. The core's fixture answers.
    const here = path.dirname(fileURLToPath(import.meta.url));
    const fixture = JSON.parse(
      readFileSync(
        path.resolve(here, '../../../../kn-protocol/ui/conformance/render/models/kn.record-pager.json'),
        'utf8',
      ),
    ) as {
      steps: {
        input: {
          kind: string;
          id?: string;
          target?: { definition: Record<string, unknown> };
          result?: { status: number; body: unknown };
        };
        expect: { effects: { kind: string; id: string; path?: string; query?: [string, string][] }[] };
      }[];
    };
    const keyOf = (requestPath: string, query: readonly [string, string][] = []) =>
      `${requestPath}?${[...query]
        .map(([name, value]) => `${name}=${value}`)
        .sort()
        .join('&')}`;
    const effects = new Map<string, string>();
    const answers = new Map<string, unknown>();
    for (const step of fixture.steps) {
      const { input } = step;
      const key = input.kind === 'answer' && input.id !== undefined ? effects.get(input.id) : undefined;
      if (key !== undefined && input.result?.status === 200) answers.set(key, input.result.body);
      for (const effect of step.expect.effects) {
        if (effect.kind === 'http' && effect.path !== undefined)
          effects.set(effect.id, keyOf(effect.path, effect.query));
      }
    }
    const definition = fixture.steps[0]?.input.target?.definition ?? {};
    const host = fakeHost(({ path: requestPath, query }) => {
      const answer = answers.get(keyOf(requestPath, query));
      return answer === undefined ? relayed(404) : relayed(200, answer);
    });
    await mountView(host);
    host.emit('ui/notifications/tool-result', viewResult({ nodes: definition.nodes, state: definition.state }, {}));
    await settle(60);
    const user = userEvent.setup();
    await user.click(await screen.findByText('Item r1'));
    await settle(60);
    for (const position of [/^2 of 5$/, /^3 of 5$/]) {
      await user.click(screen.getByTestId('kn-record-pager-next'));
      await settle(60);
      expect(screen.getByTestId('kn-record-pager-position').textContent).toMatch(position);
    }
    expect(host.relayed.every((call) => call.method === 'GET')).toBe(true);
  });
});

const OPENING = {
  definition: {},
  params: {},
  routes: [],
  origin: 'agent',
  context: { now: '2026-12-27T10:00:00Z', timeZone: 'UTC', locale: 'en-US', sizeClass: 'regular', weekStart: 1 },
};
const answerOf = (path: string, query: [string, string][] = []) => ({
  path,
  query,
  status: 200,
  headers: { ETag: '"1"' },
  body: { data: [path] },
});

/** Kn-dev spec p8/21 R3–R5, R9: the View's one relay gate. */
describe('RelayGate', () => {
  /** A bridge whose `view_request`s wait until the test answers them, in order. */
  function held() {
    const calls: { path: unknown; signal: AbortSignal | undefined; answer(value: unknown, error?: unknown): void }[] =
      [];
    const bridge: Bridge = {
      request: (_method, params, signal) =>
        new Promise((resolve, reject) => {
          const path = (params as { arguments: { path: unknown } }).arguments.path;
          calls.push({
            path,
            signal,
            answer: (value, error) => (error === undefined ? resolve(value) : reject(error)),
          });
          signal?.addEventListener('abort', () => reject(new BridgeError(-32800, 'cancelled')));
        }),
      notify: () => {},
      on: () => () => {},
    };
    return { bridge, calls };
  }

  function clock() {
    let now = 0;
    const timers: { at: number; run: () => void }[] = [];
    return {
      now: () => now,
      later: (run: () => void, ms: number) => timers.push({ at: now + ms, run }),
      advance(ms: number) {
        now += ms;
        const due = timers.filter((t) => t.at <= now);
        timers.splice(0, timers.length, ...timers.filter((t) => t.at > now));
        for (const timer of due) timer.run();
      },
      pending: () => timers.length,
    };
  }

  const ok = (status = 200, headers: Record<string, string> = {}) => ({
    isError: false,
    structuredContent: { status, headers, body: { data: [] } },
  });
  const tick = () => new Promise((resolve) => setTimeout(resolve, 0));

  it('at most maxRelaysInFlight relays pending across sessions', async () => {
    const { bridge, calls } = held();
    const gate = new RelayGate(bridge);
    gate.setLimit(2);
    const one = createViewHost(bridge, ui(), undefined, gate);
    const two = createViewHost(bridge, ui(), undefined, gate);
    const answers = [
      one.http(http('GET', '/api/a'), signal()),
      two.http(http('GET', '/api/b'), signal()),
      one.http(http('GET', '/api/c'), signal()),
      two.http(http('GET', '/api/d'), signal()),
    ];
    await tick();
    expect(calls.map((c) => c.path)).toEqual(['/api/a', '/api/b']);
    calls[1]?.answer(ok());
    await tick();
    // First in, first out.
    expect(calls.map((c) => c.path)).toEqual(['/api/a', '/api/b', '/api/c']);
    for (const call of calls) call.answer(ok());
    await tick();
    calls[3]?.answer(ok());
    await expect(Promise.all(answers)).resolves.toHaveLength(4);
    expect(gate.sending).toBe(0);
  });

  it("a disposed session's waiting effects are dropped", async () => {
    const { bridge, calls } = held();
    const gate = new RelayGate(bridge);
    gate.setLimit(1);
    const first = gate.relay(http('GET', '/api/a'), signal());
    const disposed = new AbortController();
    const waiting = gate.relay(http('GET', '/api/b'), disposed.signal);
    const later = gate.relay(http('GET', '/api/c'), signal());
    disposed.abort();
    await expect(waiting).resolves.toEqual({ failure: 'cancelled' });
    calls[0]?.answer(ok());
    await first;
    await tick();
    expect(calls.map((c) => c.path)).toEqual(['/api/a', '/api/c']);
    calls[1]?.answer(ok());
    await later;
  });

  it('an identical pending GET joins', async () => {
    const { bridge, calls } = held();
    const gate = new RelayGate(bridge);
    const a = gate.relay(http('GET', '/api/jobs', [['page[size]', '5']]), signal());
    const b = gate.relay(http('GET', '/api/jobs', [['page[size]', '5']]), signal());
    const other = gate.relay(http('GET', '/api/jobs', [['page[size]', '6']]), signal());
    await tick();
    expect(calls).toHaveLength(2);
    calls[0]?.answer(ok());
    calls[1]?.answer(ok());
    const [first, second] = await Promise.all([a, b, other]);
    expect(second).toEqual(first);
    expect(first).toMatchObject({ status: 200 });
  });

  it('429 and 503 hold new relays for Retry-After, doubling to 30 s, reset by an answer', async () => {
    const { bridge, calls } = held();
    const time = clock();
    const gate = new RelayGate(bridge, time);
    const sent = () => calls.length;
    const refuse = async (index: number, answer: unknown, error?: unknown) => {
      calls[index]?.answer(answer, error);
      await tick();
    };
    // A 429 with Retry-After: 3 holds for 3 s; the refused read is answered as it came.
    const refused = gate.relay(http('GET', '/api/a'), signal());
    await tick();
    await refuse(0, ok(429, { 'Retry-After': '3' }));
    await expect(refused).resolves.toMatchObject({ status: 429 });
    void gate.relay(http('GET', '/api/b'), signal());
    await tick();
    expect(sent()).toBe(1);
    time.advance(2_999);
    await tick();
    expect(sent()).toBe(1);
    time.advance(1);
    await tick();
    expect(sent()).toBe(2);
    // kn-mcp's 503 as the host's error, with no Retry-After: 2 s (the second refusal in a row).
    await refuse(1, undefined, new BridgeError(-32000, 'busy', { code: 'MCP_BUSY' }));
    void gate.relay(http('GET', '/api/c'), signal());
    time.advance(1_999);
    await tick();
    expect(sent()).toBe(2);
    time.advance(1);
    await tick();
    expect(sent()).toBe(3);
    // Doubling stops at 30 s.
    for (let n = 0; n < 6; n += 1) {
      await refuse(calls.length - 1, ok(503));
      void gate.relay(http('GET', `/api/d${n}`), signal());
      time.advance(30_000);
      await tick();
    }
    expect(time.pending()).toBe(0);
    // An answer resets the doubling: the next refusal holds 1 s.
    await refuse(calls.length - 1, ok());
    void gate.relay(http('GET', '/api/e'), signal());
    await tick();
    await refuse(calls.length - 1, ok(429));
    void gate.relay(http('GET', '/api/f'), signal());
    const before = sent();
    time.advance(1_000);
    await tick();
    expect(sent()).toBe(before + 1);
  });

  /** Kn-dev spec p8/37 R19a. */
  it('a primed answer is used once', async () => {
    const { bridge, calls } = held();
    const gate = new RelayGate(bridge);
    let arrive: () => void = () => {};
    const arrived = new Promise<void>((resolve) => {
      arrive = resolve;
    });
    gate.prime(
      arrived.then(() =>
        openReads(
          recording(() => Promise.resolve({ structuredContent: { contractVersion: 1, answers, complete: true } }))
            .bridge,
          OPENING,
          1_500,
        ),
      ),
    );
    const answers = [answerOf('/api/a', [['x', '1']]), answerOf('/api/left')];
    const first = gate.relay(http('GET', '/api/a', [['x', '1']]), signal());
    await tick();
    expect(calls, 'the first reads wait').toHaveLength(0);
    expect(gate.opening).toBe(true);
    arrive();
    await expect(first).resolves.toEqual({ status: 200, headers: { ETag: '"1"' }, body: { data: ['/api/a'] } });
    // The same read again, and one the open did not use, go through view_request.
    await tick();
    await tick();
    expect(gate.opening).toBe(false);
    void gate.relay(http('GET', '/api/a', [['x', '1']]), signal());
    void gate.relay(http('GET', '/api/left'), signal());
    expect(calls.map((c) => c.path)).toEqual(['/api/a', '/api/left']);
  });

  it('an unmatched read is relayed', async () => {
    const { bridge, calls } = held();
    const gate = new RelayGate(bridge);
    gate.prime(
      Promise.resolve(
        new Map([
          [
            JSON.stringify([
              '/api/a',
              [
                ['x', '1'],
                ['y', '2'],
              ],
            ]),
            { status: 200 },
          ],
        ]),
      ) as never,
    );
    void gate.relay(
      http('GET', '/api/a', [
        ['y', '2'],
        ['x', '1'],
      ]),
      signal(),
    );
    void gate.relay(http('GET', '/api/b'), signal());
    await tick();
    expect(calls.map((c) => c.path)).toEqual(['/api/a', '/api/b']);
    // It is still the first open: an equal read takes the answer.
    await expect(
      gate.relay(
        http('GET', '/api/a', [
          ['x', '1'],
          ['y', '2'],
        ]),
        signal(),
      ),
    ).resolves.toEqual({
      status: 200,
    });
  });

  /** Kn-dev spec p8/37 R19b. */
  it('an unknown, failed or late view_open falls back to relays', async () => {
    const never = new Promise<unknown>(() => {});
    const given: [string, () => Promise<unknown>][] = [
      ['unknown', () => Promise.reject(new BridgeError(-32602, 'Unknown tool'))],
      [
        'refused',
        () =>
          Promise.resolve({ isError: true, structuredContent: { contractVersion: 1, answers: [answerOf('/api/a')] } }),
      ],
      ['not a result', () => Promise.resolve(null)],
      [
        'another version',
        () => Promise.resolve({ structuredContent: { contractVersion: 2, answers: [answerOf('/api/a')] } }),
      ],
      ['late', () => never],
    ];
    for (const [name, answer] of given) {
      const time = clock();
      const frame = ui();
      const { bridge, calls } = held();
      const gate = new RelayGate(bridge);
      gate.prime(openReads(recording(answer).bridge, OPENING, 1_500, time));
      const read = createViewHost(bridge, frame, undefined, gate).http(http('GET', '/api/a'), signal());
      await tick();
      if (name === 'late') {
        time.advance(2_499);
        await tick();
        expect(calls, 'waits view-open-wait-ms and 1 s').toHaveLength(0);
        time.advance(1);
        await tick();
      }
      expect(
        calls.map((c) => c.path),
        name,
      ).toEqual(['/api/a']);
      calls[0]?.answer(ok());
      await expect(read).resolves.toMatchObject({ status: 200 });
      expect(frame.toast, name).not.toHaveBeenCalled();
      expect(frame.signedOut, name).not.toHaveBeenCalled();
    }
  });

  it('no limits means 4', async () => {
    const { bridge, calls } = held();
    const gate = new RelayGate(bridge);
    for (const limit of [undefined, 0, 17, 2.5, '3']) {
      gate.setLimit(limit);
    }
    for (const n of [1, 2, 3, 4, 5, 6]) void gate.relay(http('GET', `/api/${n}`), signal());
    await tick();
    expect(calls).toHaveLength(4);
  });
});
