/** The view app's boot and frame (kn-dev spec p8/08 R8), over the committed UI core WASM. */
import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { COPY, viewResultOf } from './app.tsx';
import { fakeHost, mountView, node, relayed, settle, viewResult } from './testing.tsx';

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

  it('contract versions 1 and 2 both open', async () => {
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
    expect(viewResultOf(viewResult({ nodes: [] }, { contractVersion: 3 }))).toBeNull();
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
