/** The view app's boot and frame (kn-dev spec p8/08 R8), over the committed UI core WASM. */

import { loadUiCore } from '@kn/ui-core';
import { fireEvent, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { COPY, captionOf, targetOf, viewResultOf } from './app.tsx';
import {
  type FakeHost,
  fakeHost,
  mountView,
  node,
  openedWith,
  relayed,
  reportResult,
  settle,
  text,
  viewResult,
} from './testing.tsx';

const JOBS = [
  { type: 'jobs', id: 'j1', attributes: { name: 'Import', status: 'done' } },
  { type: 'jobs', id: 'j2', attributes: { name: 'Export', status: 'failed' } },
];

const TABLE = {
  sources: { jobs: { kind: 'query', collection: 'jobs', pageSize: 2, select: ['name', 'status'] } },
  nodes: [
    node('table', 'kn.data-table', {
      source: 'jobs',
      label: 'Jobs',
      columns: [
        { label: 'Name', path: ['attributes', 'name'] },
        { label: 'Status', path: ['attributes', 'status'] },
      ],
    }),
  ],
};

/** A fake host that offers `openLinks` (kn-dev spec p8/10 R18). */
function linkingHost(): FakeHost {
  const base = fakeHost(() => relayed(404));
  return {
    ...base,
    async request(method, params, signal) {
      const answer = await base.request(method, params, signal);
      return method === 'ui/initialize' ? { ...(answer as object), hostCapabilities: { openLinks: {} } } : answer;
    },
  };
}

describe('the view app', () => {
  it('boots with ui/initialize, then initialized, and draws a data table from the result', async () => {
    const host = fakeHost(({ path }) =>
      path === '/api/jobs' ? relayed(200, { data: JOBS, links: {} }) : relayed(404),
    );
    await mountView(host);
    expect(host.sent.slice(0, 2).map((message) => message.method)).toEqual([
      'ui/initialize',
      'ui/notifications/initialized',
    ]);
    expect((host.sent[0]?.params as { appCapabilities?: unknown } | undefined)?.appCapabilities).toEqual({
      availableDisplayModes: ['inline', 'fullscreen'],
    });
    host.emit('ui/notifications/tool-result', viewResult(TABLE));
    await settle();
    const rows = await screen.findAllByTestId('view-node-table-table-row');
    expect(rows.map((row) => row.textContent)).toEqual(['Importdone', 'Exportfailed']);
    expect(screen.getByTestId('mcp-view-title').textContent).toBe('Open jobs');
    expect(host.relayed.some((call) => call.path === '/api/jobs')).toBe(true);
  });

  it('the caption is shown and no definition hides it', async () => {
    const host = fakeHost(() => relayed(404));
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult({ nodes: [node('alert', 'kn.alert', { title: COPY.caption })] }),
    );
    await settle();
    expect(screen.getByTestId('mcp-view-caption').textContent).toBe(COPY.caption);
    expect(screen.getByTestId('mcp-view-caption').closest('[data-testid="mcp-view"]')).not.toBeNull();
  });

  it('contract versions 1, 2 and 3 open', async () => {
    // Kn-dev spec p8/10 R10: version 2 adds origin, view, routes and readOnly.
    expect(viewResultOf(viewResult({ nodes: [] }))?.origin).toBe('agent');
    const second = viewResultOf(
      viewResult(
        { nodes: [] },
        {
          contractVersion: 2,
          origin: 'saved',
          view: 'tenant.pipeline',
          readOnly: true,
          routes: [{ name: 'core.app.record', path: '/app/o/:collection/:id' }, { name: 'bad' }],
        },
      ),
    );
    expect(second?.contractVersion).toBe(2);
    expect(second?.view).toBe('tenant.pipeline');
    expect(second?.routes).toEqual([{ name: 'core.app.record', path: '/app/o/:collection/:id' }]);
    // A model-written view never links into the workspace, whatever it carries (Q4).
    expect(
      viewResultOf(
        viewResult({ nodes: [] }, { contractVersion: 2, origin: 'agent', routes: [{ name: 'x', path: '/x' }] }),
      )?.routes,
    ).toEqual([]);
    // Kn-dev spec p8/17 R21: version 3 adds the origin `draft`, which names no view and links nothing.
    const draft = viewResultOf(
      viewResult(
        { nodes: [] },
        {
          contractVersion: 3,
          origin: 'draft',
          view: 'tenant.quote-page',
          params: { collection: 'quotes', id: 'q1' },
          routes: [{ name: 'core.app.record', path: '/app/o/:collection/:id' }],
          readOnly: true,
        },
      ),
    );
    expect(draft?.contractVersion).toBe(3);
    expect(draft?.origin).toBe('draft');
    expect(draft?.view).toBeNull();
    expect(draft?.routes).toEqual([]);
    expect(draft?.params).toEqual({ collection: 'quotes', id: 'q1' });
    expect(
      viewResultOf(viewResult({ nodes: [] }, { contractVersion: 3, origin: 'record', view: null, routes: [] }))?.origin,
    ).toBe('record');
    // `draft` is version 3's: an older result that names it is a model-written view.
    expect(viewResultOf(viewResult({ nodes: [] }, { contractVersion: 2, origin: 'draft', routes: [] }))?.origin).toBe(
      'agent',
    );
    expect(viewResultOf(viewResult({ nodes: [] }, { contractVersion: 4 }))).toBeNull();
    expect(viewResultOf(viewResult({ nodes: [] }, { contractVersion: 5 }))).toBeNull();
    const host = fakeHost(() => relayed(404));
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult(
        { nodes: [node('alert', 'kn.alert', { title: 'Hi' })] },
        { contractVersion: 2, origin: 'saved', view: 'tenant.pipeline', routes: [], readOnly: true },
      ),
    );
    await settle();
    // R19: an admin-written page's caption.
    expect(screen.getByTestId('mcp-view-caption').textContent).toBe(COPY.workspaceCaption);
  });

  it('contract version 4 is a report, by its id or its definition', () => {
    // Kn-dev spec p11/03 R7.
    const page = { title: 'Won deals', parameters: [], datasets: [], layout: {}, actions: [] };
    const routes = [{ name: 'core.app.report', path: '/app/reports/:id' }];
    const saved = viewResultOf(reportResult({ page, id: 'r1', parameters: { stage: 'won' } }, { routes }));
    expect(saved?.origin).toBe('report');
    expect(saved?.definition).toBeNull();
    expect(saved?.routes).toEqual(routes);
    expect(captionOf('report')).toBe('From your Kelta workspace');
    expect(saved === null ? null : targetOf(saved)).toEqual({
      reportPage: { given: { page, id: 'r1', parameters: { stage: 'won' } } },
    });

    // The model's own report links nothing, whatever the result carries.
    const definition = { schemaVersion: 1 };
    const draft = viewResultOf(reportResult({ page, definition }, { origin: 'report', routes }));
    expect(draft?.origin).toBe('report-draft');
    expect(draft?.routes).toEqual([]);
    expect(captionOf('report-draft')).toBe('A draft by your assistant, not saved');
    expect(draft === null ? null : targetOf(draft)).toEqual({
      reportPage: { given: { page, definition, parameters: {} } },
    });

    for (const report of [undefined, {}, { page }, { page, id: 'r1', definition }, { id: 'r1' }, { page, id: 7 }]) {
      expect(viewResultOf(reportResult(report)), JSON.stringify(report)).toBeNull();
    }
    // An older version holds no report.
    expect(viewResultOf(reportResult({ page, id: 'r1' }, { contractVersion: 3 }))).toBeNull();
  });

  it('a report runs once, in one POST, and view_open is not called', async () => {
    // Kn-dev spec p11/03 R6–R8: the page came with the result, so its run is the only request.
    const layout = { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes: [] };
    const page = { title: 'Won deals', parameters: [], datasets: [], layout, actions: [] };
    const host = fakeHost(
      () => relayed(503),
      undefined,
      () => openedWith([]),
    );
    await mountView(host);
    host.emit('ui/notifications/tool-result', reportResult({ page, id: 'r1', parameters: {} }));
    await settle();
    expect(screen.getByTestId('mcp-view-caption').textContent).toBe(COPY.workspaceCaption);
    expect(host.opened).toHaveLength(0);
    const posts = host.relayed.filter(({ method }) => method === 'POST');
    expect(posts).toHaveLength(1);
    expect(posts[0]).toMatchObject({
      path: '/api/report-runs',
      body: { data: { type: 'report-runs', relationships: { report: { data: { type: 'reports', id: 'r1' } } } } },
    });
  });

  it("a draft's caption says not saved", async () => {
    // Kn-dev spec p8/17 R21.
    const host = fakeHost(() => relayed(404));
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult(
        { nodes: [node('alert', 'kn.alert', { title: 'Hi' })] },
        {
          contractVersion: 3,
          origin: 'draft',
          view: null,
          params: { collection: 'quotes', id: 'q1' },
          routes: [],
          readOnly: true,
        },
      ),
    );
    await settle();
    expect(screen.getByTestId('mcp-view-caption').textContent).toBe('A draft drawn by your agent, not saved');
    expect(COPY.draftCaption).toBe('A draft drawn by your agent, not saved');
  });

  it("a draft's button shows the draft toast and links nothing", async () => {
    // Kn-dev spec p8/17 R21: the read-only session turns `invoke` inert (p8/10 R14); the toast says
    // why, with no workspace link, even where the host offers links.
    const host = linkingHost();
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult(
        {
          actions: { call: { kind: 'invoke', adapter: 'module', operation: 'billing.sync' } },
          nodes: [
            { ...node('go', 'kn.button', {}, { children: [text('goText', 'Sync')] }), events: { click: ['call'] } },
          ],
        },
        {
          contractVersion: 3,
          origin: 'draft',
          view: null,
          params: { collection: 'quotes', id: 'q1' },
          routes: [],
          readOnly: true,
        },
      ),
    );
    await settle();
    fireEvent.click(screen.getByRole('button', { name: 'Sync' }));
    await settle();
    const toasts = screen.getByTestId('mcp-view-toasts');
    expect(toasts.textContent).toBe('This is a draft your agent wrote. Its buttons work once it is saved in Kelta.');
    expect(COPY.draftReadOnly).toBe(toasts.textContent);
    expect(screen.queryByTestId('mcp-view-toast-link')).toBeNull();
    expect(host.sent.some((message) => message.method === 'ui/open-link')).toBe(false);
    expect(host.relayed).toHaveLength(0);
  });

  it("a model-written view's button shows the read-only toast", async () => {
    // The control: kn-dev spec p8/10 R15's text for every origin but `draft`, with its link.
    const host = linkingHost();
    await mountView(host);
    host.emit(
      'ui/notifications/tool-result',
      viewResult({
        actions: { call: { kind: 'invoke', adapter: 'module', operation: 'billing.sync' } },
        nodes: [
          { ...node('go', 'kn.button', {}, { children: [text('goText', 'Sync')] }), events: { click: ['call'] } },
        ],
      }),
    );
    await settle();
    fireEvent.click(screen.getByRole('button', { name: 'Sync' }));
    await settle();
    expect(screen.getByTestId('mcp-view-toasts').textContent).toContain(COPY.readOnly);
    expect(screen.getByTestId('mcp-view-toast-link').getAttribute('href')).toBe('https://kelta.test/acme/app');
  });

  it('a result that is not a Kelta view shows the error state', async () => {
    const host = fakeHost(() => relayed(404));
    await mountView(host);
    host.emit('ui/notifications/tool-result', { structuredContent: { kind: 'something-else', contractVersion: 1 } });
    await settle();
    expect(screen.getByTestId('mcp-view-not-a-view').textContent).toBe(COPY.notAView);
    expect(host.relayed).toHaveLength(0);
  });

  it('when loadUiCore fails the View shows its error state', async () => {
    const host = fakeHost(() => relayed(404));
    // A host whose policy refuses WebAssembly compilation (R6a).
    await mountView(host, { loadCore: () => Promise.reject(new WebAssembly.CompileError('refused')) });
    host.emit('ui/notifications/tool-result', viewResult(TABLE));
    await settle();
    expect(screen.getByTestId('mcp-view-cannot-draw').textContent).toBe(COPY.cannotDraw);
  });

  it('takes the theme from the host context', async () => {
    const host = fakeHost(() => relayed(404), { theme: 'dark', locale: 'de-DE', timeZone: 'Europe/Berlin' });
    await mountView(host);
    host.emit('ui/notifications/tool-result', viewResult({ nodes: [node('alert', 'kn.alert', { title: 'Hi' })] }));
    await settle();
    expect(document.documentElement.dataset.theme).toBe('dark');
  });
});

/** Kn-dev spec p8/37 R19a, R19b: the first open's reads in one call. */
describe('the first open reads through view_open', () => {
  const rows = (query: unknown) => ({
    path: '/api/jobs',
    query,
    status: 200,
    headers: {},
    body: { data: JOBS, links: {} },
  });
  /** The query the View's core asks `/api/jobs` with, learnt from a View without `view_open`. */
  async function asked(definition: Record<string, unknown>, now: string): Promise<[string, string][]> {
    const host = fakeHost(() => relayed(200, { data: JOBS, links: {} }));
    const view = await mountView(host, { now: () => now });
    host.emit('ui/notifications/tool-result', viewResult(definition));
    await settle();
    view.unmount();
    return host.relayed.find((call) => call.path === '/api/jobs')?.query ?? [];
  }

  it('a refresh reads through view_request', async () => {
    const query = await asked(TABLE, '2026-12-27T10:00:00.000Z');
    const host = fakeHost(
      () => relayed(200, { data: JOBS, links: {} }),
      undefined,
      () => openedWith([rows(query)]),
    );
    await mountView(host);
    host.emit('ui/notifications/tool-result', viewResult(TABLE, { contractVersion: 3, origin: 'agent' }));
    await settle();
    expect(await screen.findAllByTestId('view-node-table-table-row')).toHaveLength(2);
    expect(host.opened).toHaveLength(1);
    expect(host.opened[0]).toMatchObject({ origin: 'agent', params: {}, routes: [] });
    expect(host.relayed).toHaveLength(0);
    fireEvent.click(screen.getByTestId('mcp-view-refresh'));
    await settle();
    expect(host.relayed.map((call) => call.path)).toEqual(['/api/jobs']);
    // A re-open does not ask again either.
    host.emit('ui/notifications/host-context-changed', { theme: 'dark' });
    await settle();
    expect(host.relayed).toHaveLength(2);
    expect(host.opened).toHaveLength(1);
  });

  it('the core opens with the now it sent', async () => {
    const recent = {
      ...TABLE,
      sources: {
        jobs: {
          ...TABLE.sources.jobs,
          filter: { createdAt: { gte: { $formula: 'NOW()' } } },
        },
      },
    };
    // A clock that moves at every reading.
    let second = 0;
    const now = () => new Date(Date.UTC(2026, 11, 27, 10, 0, second++)).toISOString();
    const host = fakeHost(
      () => relayed(200, { data: JOBS, links: {} }),
      undefined,
      () => openedWith([]),
    );
    await mountView(host, { now });
    host.emit('ui/notifications/tool-result', viewResult(recent));
    await settle();
    const sent = (host.opened[0]?.context as { now: string } | undefined)?.now ?? 'never sent';
    expect(host.opened[0]?.context).toEqual({
      now: sent,
      timeZone: 'UTC',
      locale: 'en-US',
      sizeClass: 'regular',
      weekStart: 1,
    });
    const query = JSON.stringify(host.relayed.find((call) => call.path === '/api/jobs')?.query);
    expect(query).toContain(sent.slice(0, 19));
  });

  it('with no view_open on the install none is called', async () => {
    const host = fakeHost(
      () => relayed(200, { data: JOBS, links: {} }),
      undefined,
      () => openedWith([]),
    );
    await mountView(host);
    host.emit('ui/notifications/tool-result', viewResult(TABLE, { limits: { viewOpenWaitMs: 0 } }));
    await settle();
    expect(host.opened).toHaveLength(0);
    expect(host.relayed.some((call) => call.path === '/api/jobs')).toBe(true);
  });
});

/** Kn-dev spec p8/21 R1, R2: when the View opens again, and never twice at once. */
describe('the view app opens once per material change', () => {
  /** `loadUiCore`, counted; `hold` makes each later load wait until the test releases it. */
  function countedLoads() {
    const loads = { started: 0, running: 0, most: 0, release: [] as (() => void)[], hold: false };
    const loadCore: typeof loadUiCore = async (...args) => {
      loads.started += 1;
      loads.running += 1;
      loads.most = Math.max(loads.most, loads.running);
      try {
        if (loads.hold) await new Promise<void>((resolve) => loads.release.push(resolve));
        return await loadUiCore(...args);
      } finally {
        loads.running -= 1;
      }
    };
    return { loads, loadCore };
  }

  const ALERT = { nodes: [node('alert', 'kn.alert', { title: 'Hi' })] };
  const changed = (host: FakeHost, context: Record<string, unknown>) =>
    host.emit('ui/notifications/host-context-changed', context);

  it('a size change or a same-class width change opens nothing', async () => {
    const host = fakeHost(() => relayed(404));
    const { loads, loadCore } = countedLoads();
    await mountView(host, { loadCore });
    host.emit('ui/notifications/tool-result', viewResult(ALERT));
    await settle();
    expect(loads.started).toBe(1);
    changed(host, { containerDimensions: { height: 900 } });
    changed(host, { containerDimensions: { width: 820, height: 1200 } });
    changed(host, { containerDimensions: { width: 600 } });
    await settle();
    expect(loads.started).toBe(1);
  });

  it('theme, locale, zone and size class each open once', async () => {
    const host = fakeHost(() => relayed(404));
    const { loads, loadCore } = countedLoads();
    await mountView(host, { loadCore });
    host.emit('ui/notifications/tool-result', viewResult(ALERT));
    await settle();
    const steps: [Record<string, unknown>, number][] = [
      [{ theme: 'dark' }, 2],
      [{ theme: 'dark' }, 2],
      [{ locale: 'de-DE' }, 3],
      [{ timeZone: 'Europe/Berlin' }, 4],
      [{ containerDimensions: { width: 500 } }, 5],
      [{ containerDimensions: { width: 420 } }, 5],
      [{ containerDimensions: { width: 900 } }, 6],
    ];
    for (const [context, expected] of steps) {
      changed(host, context);
      await settle();
      expect(loads.started, JSON.stringify(context)).toBe(expected);
    }
  });

  it('a change during a load starts one more open, never two runtimes', async () => {
    const host = fakeHost(() => relayed(404));
    const { loads, loadCore } = countedLoads();
    await mountView(host, { loadCore });
    host.emit('ui/notifications/tool-result', viewResult(ALERT));
    await settle();
    loads.hold = true;
    changed(host, { theme: 'dark' });
    await settle(2);
    changed(host, { locale: 'de-DE' });
    changed(host, { timeZone: 'Europe/Berlin' });
    await settle(2);
    expect(loads.started).toBe(2);
    loads.hold = false;
    for (const release of loads.release.splice(0)) release();
    await settle();
    // The two changes during the load make one more open, with the latest context.
    expect(loads.started).toBe(3);
    expect(loads.most).toBe(1);
    expect(screen.getByTestId('view-node-alert')).not.toBeNull();
  });

  it("a disposed runtime's pending relays are aborted", async () => {
    const base = fakeHost(() => new Promise(() => {}));
    const signals: AbortSignal[] = [];
    const host: FakeHost = {
      ...base,
      request(method, params, signal) {
        const relay = (params as { name?: unknown } | null)?.name === 'view_request';
        if (relay && signal !== undefined) signals.push(signal);
        return base.request(method, params, signal);
      },
    };
    await mountView(host);
    host.emit('ui/notifications/tool-result', viewResult(TABLE));
    await settle();
    expect(signals.length).toBeGreaterThan(0);
    expect(signals.every((signal) => !signal.aborted)).toBe(true);
    const before = signals.length;
    changed(host, { theme: 'dark' });
    await settle();
    expect(signals.slice(0, before).every((signal) => signal.aborted)).toBe(true);
  });
});
