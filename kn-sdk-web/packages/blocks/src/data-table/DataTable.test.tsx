/** `kn.data-table` in a view, through the shared core (kn-dev spec p4/16 G2, G9, p2/46 R25, R33). */
import type { AnswerResult, FilesSaveEffect, HttpEffect } from '@kn/ui-core';
import { screen, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { apiAnswer, moduleAnswer, moduleHttp } from '../module-route-button/coreModules.ts';
import { component, renderCoreView } from '../testing/coreView.tsx';
import type { ModuleCall } from '../testing/moduleCalls.ts';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { DataTableNode } from './DataTable.tsx';

const JOBS = [
  { type: 'jobs', id: 'j1', attributes: { name: 'Import', status: 'done', run: 'r1', file: 'import.log' } },
  { type: 'jobs', id: 'j2', attributes: { name: '<b>Export</b>', status: 'Failed', run: null, file: null } },
];

const COLUMNS = [
  { label: 'Name', path: ['attributes', 'name'] },
  { label: 'Status', path: ['attributes', 'status'], format: 'status' },
];

const MANIFEST = {
  messages: {
    'blocks.dataTable.fileName': 'download',
    'blocks.moduleRoute.failed': 'The action failed.',
    'jobs.retry.confirm': 'Retry this job?',
    'module.ops.error.JOB-BUSY': 'The job is busy.',
  },
  routes: [{ name: 'jobs.run', path: '/jobs/:run' }],
  moduleRoutes: [
    { module: 'ops', key: 'retry', path: '/jobs/*/retries', methods: ['POST'] },
    { module: 'ops', key: 'log', path: '/jobs/*/log', methods: ['GET'] },
    {
      module: 'ops',
      key: 'pay',
      path: '/checkout',
      methods: ['POST'],
      answer: { kind: 'redirect', hosts: ['pay.example.com'] },
    },
  ],
};

const ACTIONS = [
  { kind: 'navigate', label: 'Open', route: 'jobs.run', params: { run: ['attributes', 'run'] } },
  {
    kind: 'moduleRoute',
    label: 'Retry',
    module: 'ops',
    route: 'retry',
    params: [['id']],
    type: 'retries',
    confirm: 'jobs.retry.confirm',
  },
  {
    kind: 'moduleRoute',
    label: 'Log',
    module: 'ops',
    route: 'log',
    params: [['id']],
    save: true,
    fileName: ['attributes', 'file'],
  },
  { kind: 'moduleRoute', label: 'Pay', module: 'ops', route: 'pay' },
];

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.data-table');
  if (entry === undefined) throw new Error('kn.data-table is not compiled');
  return new Map([...base, ['kn.data-table', { ...entry, Component: DataTableNode as never }]]);
}

interface Options {
  readonly props?: Record<string, unknown>;
  readonly pages?: ReadonlyArray<AnswerResult | null>;
  readonly answer?: (call: ModuleCall) => ReturnType<typeof moduleAnswer>;
  readonly saved?: AnswerResult;
}

async function mount(options: Options = {}) {
  const definition = {
    state: { chosen: { default: null, schema: { type: ['string', 'null'], maxLength: 64 } } },
    sources: { jobs: { kind: 'query', collection: 'jobs', pageSize: 2, select: ['name', 'status', 'run', 'file'] } },
    nodes: [component('table', 'kn.data-table', { source: 'jobs', columns: COLUMNS, label: 'Jobs', ...options.props })],
  };
  const pages = [...(options.pages ?? [apiAnswer(200, { data: JOBS, links: {} })])];
  const last = pages.at(-1) ?? null;
  const http = moduleHttp(
    definition,
    options.answer ?? (() => moduleAnswer(201, { data: { type: 'retries', id: 'x1' } })),
    (effect: HttpEffect) =>
      (effect.path === '/api/jobs' ? (pages.length > 1 ? pages.shift() : last) : undefined) ?? undefined,
  );
  const saveFile = vi.fn((_effect: FilesSaveEffect, _signal: AbortSignal) =>
    Promise.resolve(options.saved ?? ({ status: 200, headers: {} } as AnswerResult)),
  );
  const harness = await renderCoreView({
    definition,
    manifest: MANIFEST,
    registry: registry(),
    host: { http: http.http, saveFile },
  });
  return { ...harness, calls: http.calls, reads: http.reads, saveFile };
}

const rows = () => screen.getAllByTestId('view-node-table-table-row');
const actionsOf = (row: number) => within(rows()[row] as HTMLElement).queryAllByTestId('view-node-table-table-action');

describe('kn.data-table (view)', () => {
  it('draws the cells as text, a status as a badge', async () => {
    await mount();
    await screen.findAllByTestId('view-node-table-table-row');
    expect(rows()).toHaveLength(2);
    const cells = within(rows()[0] as HTMLElement)
      .getAllByRole('cell')
      .map((cell) => cell.textContent);
    expect(cells).toEqual(['Import', 'done']);
    // Cells are text: markup in a value is not markup.
    expect(within(rows()[1] as HTMLElement).getAllByRole('cell')[0]?.textContent).toBe('<b>Export</b>');
    expect(document.querySelector('b')).toBeNull();
    expect(screen.getByRole('table').getAttribute('aria-label')).toBe('Jobs');
  });

  it('shows the empty row', async () => {
    await mount({ pages: [apiAnswer(200, { data: [], links: {} })] });
    expect((await screen.findByTestId('view-node-table-table-empty')).textContent).toBe('Nothing to show');
  });

  it('a failed read retries', async () => {
    const harness = await mount({ pages: [apiAnswer(500, { errors: [{ status: '500' }] })] });
    await screen.findByTestId('view-node-table-table-error');
    const before = harness.reads.length;
    await userEvent.click(screen.getByRole('button', { name: 'Retry' }));
    await harness.settle();
    expect(harness.reads.length).toBeGreaterThan(before);
  });

  it('load more reads the next page and appends', async () => {
    const harness = await mount({
      pages: [
        apiAnswer(200, { data: JOBS, links: { next: '/api/jobs?page[number]=2&page[size]=2' } }),
        apiAnswer(200, {
          data: [{ type: 'jobs', id: 'j3', attributes: { name: 'Sync', status: 'running' } }],
          links: {},
        }),
      ],
    });
    await userEvent.click(await screen.findByTestId('view-node-table-table-more'));
    await harness.settle();
    expect(harness.reads.at(-1)?.query).toEqual([
      ['page[number]', '2'],
      ['page[size]', '2'],
    ]);
    expect(rows()).toHaveLength(3);
    expect(screen.queryByTestId('view-node-table-table-more')).toBeNull();
  });

  it('select writes the row key', async () => {
    const harness = await mount({ props: { select: 'chosen' } });
    const [first] = await screen.findAllByTestId('view-node-table-table-select');
    expect(first?.getAttribute('aria-pressed')).toBe('false');
    await userEvent.click(first as HTMLElement);
    await harness.settle();
    expect(screen.getAllByTestId('view-node-table-table-select')[0]?.getAttribute('aria-pressed')).toBe('true');
    expect(rows()[0]?.getAttribute('aria-selected')).toBe('true');
  });

  it('row actions: only those a row can take; navigate with the row params', async () => {
    const harness = await mount({ props: { rowActions: ACTIONS } });
    await screen.findAllByTestId('view-node-table-table-row');
    expect(actionsOf(0).map((button) => button.textContent)).toEqual(['Open', 'Retry', 'Log', 'Pay']);
    // j2 has no run: no Open that would land on the wrong record.
    expect(actionsOf(1).map((button) => button.textContent)).toEqual(['Retry', 'Log', 'Pay']);
    await userEvent.click(actionsOf(0)[0] as HTMLElement);
    await harness.settle();
    expect(harness.host.navigate).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(harness.host.navigate.mock.calls[0])).toContain('r1');
  });

  it('row actions: confirm first, then the call; a module error shows at the row', async () => {
    const harness = await mount({
      props: { rowActions: ACTIONS },
      answer: () => moduleAnswer(409, { errors: [{ status: '409', code: 'JOB_BUSY' }] }),
    });
    await screen.findAllByTestId('view-node-table-table-row');
    await userEvent.click(actionsOf(0)[1] as HTMLElement);
    await harness.settle();
    expect(await screen.findByText('Retry this job?')).toBeTruthy();
    expect(harness.calls).toHaveLength(0);
    await userEvent.click(screen.getByTestId('confirm-dialog-confirm'));
    await harness.settle();
    expect(harness.calls[0]?.method).toBe('POST');
    expect(harness.calls[0]?.path).toBe('/example/modules/ops/jobs/j1/retries');
    expect(JSON.parse(harness.calls[0]?.body as string)).toEqual({ data: { type: 'retries' } });
    expect(within(rows()[0] as HTMLElement).getByTestId('view-node-table-table-action-error').textContent).toBe(
      'The job is busy.',
    );
  });

  it('row actions: a save goes to the host, named by the row', async () => {
    const harness = await mount({ props: { rowActions: ACTIONS } });
    await screen.findAllByTestId('view-node-table-table-row');
    await userEvent.click(actionsOf(0)[2] as HTMLElement);
    await harness.settle();
    expect(harness.saveFile).toHaveBeenCalledTimes(1);
    expect(harness.saveFile.mock.calls[0]?.[0]).toMatchObject({ path: '/modules/ops/jobs/j1/log', name: 'import.log' });
    expect(screen.queryByTestId('view-node-table-table-action-error')).toBeNull();
  });

  it('row actions: a redirect opens only a declared host', async () => {
    let url = 'https://evil.example.com/x';
    const harness = await mount({
      props: { rowActions: ACTIONS },
      answer: () => moduleAnswer(200, { data: { type: 'checkouts', id: 'c1', attributes: { url } } }),
    });
    await screen.findAllByTestId('view-node-table-table-row');
    await userEvent.click(actionsOf(0)[3] as HTMLElement);
    await harness.settle();
    expect(harness.host.openExternal).not.toHaveBeenCalled();
    expect(within(rows()[0] as HTMLElement).getByTestId('view-node-table-table-action-error').textContent).toBe(
      'The action failed.',
    );
    url = 'https://pay.example.com/s/1';
    await userEvent.click(actionsOf(0)[3] as HTMLElement);
    await harness.settle();
    expect(harness.host.openExternal).toHaveBeenCalledWith('https://pay.example.com/s/1', false, true);
  });
});
