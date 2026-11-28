import { ApiError } from '@kn/sdk';
import { I18nProvider } from '@kn/ui';
import { act, cleanup, fireEvent, render, screen, waitFor, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { BlocksNavigation } from '../context.tsx';
import type { Files, FileToSave } from '../files.ts';
import type { ModuleRouteRef } from '../module-route-button/redirect.ts';
import type { FakeServer } from '../testing/fakeServer.ts';
import { FakeBlocks, sampleServer } from '../testing/harness.tsx';
import { moduleAnswer, withModuleRoutes } from '../testing/moduleCalls.ts';
import { MESSAGES } from '../testing/render.tsx';
import { StaticSources } from '../testing/sources.tsx';
import type { SourcePaging } from '../view-runtime/controller.ts';
import { DataTable, type DataTableProps } from './DataTable.tsx';
import { formatBytes, formatCell, formatDuration } from './format.ts';

afterEach(cleanup);

const ROWS = [
  { id: 'f1', name: 'report.pdf', size: 1_500_000, took: 1250, status: 'STORED', at: '2026-11-20T10:00:00Z' },
  { id: 'f2', name: 'photo.jpg', size: 512, took: 42, status: 'FAILED', at: null },
];

const COLUMNS: DataTableProps['columns'] = [
  { label: 'Name', path: ['name'] },
  { label: 'Size', path: ['size'], format: 'bytes' },
  { label: 'Took', path: ['took'], format: 'duration' },
  { label: 'Status', path: ['status'], format: 'status' },
];

function mount(
  props: Partial<DataTableProps> = {},
  options: {
    readonly source?: unknown;
    readonly paging?: SourcePaging;
    readonly server?: FakeServer;
    readonly routes?: readonly ModuleRouteRef[];
    readonly navigation?: BlocksNavigation;
    readonly files?: Files;
    readonly onLoadMore?: (name: string) => void;
    readonly onReread?: () => void;
  } = {},
): void {
  const tree: ReactNode = (
    <I18nProvider messages={MESSAGES}>
      <FakeBlocks
        server={options.server ?? sampleServer()}
        moduleRoutes={options.routes ?? []}
        {...(options.navigation === undefined ? {} : { navigation: options.navigation })}
        {...(options.files === undefined ? {} : { files: options.files })}
      >
        <StaticSources
          sources={{ files: options.source ?? { data: ROWS, meta: null, error: null } }}
          paging={options.paging === undefined ? {} : { files: options.paging }}
          onLoadMore={options.onLoadMore}
          onReread={options.onReread}
        >
          <DataTable source="files" columns={COLUMNS} label="Files" {...props} />
        </StaticSources>
      </FakeBlocks>
    </I18nProvider>
  );
  render(tree);
}

describe('kn.data-table (kn-dev spec p4/16 G2)', () => {
  it('formats', () => {
    expect(formatBytes(512, 'en')).toBe('512 B');
    expect(formatBytes(1_500_000, 'en')).toBe('1.5 MB');
    expect(formatDuration(42, 'en')).toBe('42 ms');
    expect(formatDuration(1250, 'en')).toBe('1.25 s');
    expect(formatDuration(185_000, 'en')).toBe('3 min 5 s');
    expect(formatDuration(7_440_000, 'en')).toBe('2 h 4 min');
    expect(formatCell(1234.5, 'number', 'en')).toBe('1,234.5');
    expect(formatCell(null, 'number')).toBe('');
    // A value the format cannot read stays visible as text.
    expect(formatCell('soon', 'datetime')).toBe('soon');
    expect(formatCell({ a: 1 }, 'text')).toBe('{"a":1}');
    expect(formatCell('2026-11-20T10:00:00Z', 'datetime', 'en')).toMatch(/2026/);

    mount();
    const rows = screen.getAllByTestId('data-table-row');
    expect(rows).toHaveLength(2);
    const cells = within(rows[0] as HTMLElement)
      .getAllByRole('cell')
      .map((cell) => cell.textContent);
    expect(cells).toEqual(['report.pdf', '1.5 MB', '1.25 s', 'STORED']);
    // Cells are text: markup in a value is not markup.
    cleanup();
    mount({}, { source: { data: [{ id: 'x', name: '<b>bold</b>' }], meta: null, error: null } });
    expect(screen.getAllByRole('cell')[0]?.textContent).toBe('<b>bold</b>');
    expect(document.querySelector('b')).toBeNull();
  });

  it('shows the empty row, the placeholder and the retry', () => {
    mount({}, { source: { data: [], meta: null, error: null } });
    expect(screen.getByTestId('data-table-empty').textContent).toBe('Nothing to show');
    cleanup();
    mount({}, { source: 'pending' });
    expect(screen.getByTestId('data-table-loading')).toBeTruthy();
    cleanup();
    mount({}, { source: 'error' });
    expect(screen.getByTestId('data-table-error')).toBeTruthy();
  });

  it('load more', () => {
    const onLoadMore = vi.fn();
    mount({}, { paging: { more: true, loading: false, failed: false }, onLoadMore });
    fireEvent.click(screen.getByTestId('data-table-more'));
    expect(onLoadMore).toHaveBeenCalledWith('files');
    cleanup();
    mount({}, { paging: { more: true, loading: true, failed: false } });
    expect((screen.getByTestId('data-table-more') as HTMLButtonElement).disabled).toBe(true);
    cleanup();
    mount();
    expect(screen.queryByTestId('data-table-more')).toBeNull();
  });

  it('row actions: navigate with params from the row', () => {
    const navigate = vi.fn();
    mount(
      { rowActions: [{ kind: 'navigate', label: 'Open', route: 'files.detail', params: { id: ['id'] } }] },
      { navigation: { href: () => '#', navigate, openExternal: vi.fn() } },
    );
    fireEvent.click(screen.getAllByTestId('data-table-action')[1] as HTMLElement);
    expect(navigate).toHaveBeenCalledWith('files.detail', { id: 'f2' });
  });

  it('row actions: a module route call rereads after a 2xx, and shows the module message otherwise', async () => {
    const routes: ModuleRouteRef[] = [
      { module: 'sample-files', key: 'file', path: '/files/*', methods: ['GET', 'DELETE'] },
    ];
    let status = 204;
    const { server, moduleRoute } = withModuleRoutes(sampleServer(), () =>
      status === 204
        ? moduleAnswer(204, undefined)
        : moduleAnswer(409, { errors: [{ status: '409', code: 'FILE_IN_USE', detail: 'The file is in use.' }] }),
    );
    const onReread = vi.fn();
    mount(
      {
        rowActions: [
          {
            kind: 'moduleRoute',
            label: 'Delete',
            module: 'sample-files',
            route: 'file',
            method: 'DELETE',
            params: [['id']],
          },
        ],
      },
      { server, routes, onReread },
    );
    await act(async () => {
      fireEvent.click(screen.getAllByTestId('data-table-action')[0] as HTMLElement);
    });
    await waitFor(() => expect(onReread).toHaveBeenCalledTimes(1));
    const call = moduleRoute.mock.calls[0]?.[0];
    expect(call?.method).toBe('DELETE');
    expect(call?.path).toBe(`/${server.client.slug}/modules/sample-files/files/f1`);
    expect(call?.body).toBeUndefined();
    status = 409;
    await act(async () => {
      fireEvent.click(screen.getAllByTestId('data-table-action')[1] as HTMLElement);
    });
    await waitFor(() => expect(screen.getByTestId('data-table-action-error').textContent).toBe('The file is in use.'));
    expect(onReread).toHaveBeenCalledTimes(1);
  });

  describe('row actions: save a module route file', () => {
    const routes: ModuleRouteRef[] = [
      { module: 'sample-files', key: 'content', path: '/files/*/content', methods: ['GET'] },
    ];
    const SAVE: NonNullable<DataTableProps['rowActions']>[number] = {
      kind: 'moduleRoute',
      label: 'Download',
      module: 'sample-files',
      route: 'content',
      save: true,
      params: [['id']],
      fileName: ['name'],
    };

    function recordingFiles() {
      const saved: FileToSave[] = [];
      const files: Files = {
        pick: () => Promise.resolve([]),
        save: vi.fn((file: FileToSave) => {
          saved.push(file);
          return Promise.resolve();
        }),
      };
      return { files, saved };
    }

    function fileAnswer(headers: Record<string, string>, bytes: Uint8Array) {
      return {
        status: 200,
        headers: new Headers(headers),
        body: bytes.slice().buffer as ArrayBuffer,
        requestId: null,
      };
    }

    async function clickFirst(): Promise<void> {
      await act(async () => {
        fireEvent.click(screen.getAllByTestId('data-table-action')[0] as HTMLElement);
      });
    }

    it('a save names the file from Content-Disposition', async () => {
      const bytes = new Uint8Array([37, 80, 68, 70]);
      const { server, moduleRoute } = withModuleRoutes(sampleServer(), () =>
        fileAnswer(
          {
            'content-type': 'application/pdf; charset=binary',
            'content-disposition': `attachment; filename="x.pdf"; filename*=UTF-8''..%2F%E2%82%ACreport.pdf`,
          },
          bytes,
        ),
      );
      const { files, saved } = recordingFiles();
      mount({ rowActions: [SAVE] }, { server, routes, files });
      await clickFirst();
      await waitFor(() => expect(saved).toHaveLength(1));
      const call = moduleRoute.mock.calls[0]?.[0];
      expect(call?.method).toBe('GET');
      expect(call?.path).toBe(`/${server.client.slug}/modules/sample-files/files/f1/content`);
      // The name drops path separators; the type drops its parameters.
      expect(saved[0]?.name).toBe('..\u20acreport.pdf');
      expect(saved[0]?.type).toBe('application/pdf');
      expect(Array.from(saved[0]?.data as Uint8Array)).toEqual([37, 80, 68, 70]);
      expect(screen.queryByTestId('data-table-action-error')).toBeNull();
    });

    it("a save with no Content-Disposition is named by the row's path", async () => {
      const { server } = withModuleRoutes(sampleServer(), () =>
        fileAnswer({ 'content-type': 'application/pdf' }, new Uint8Array([1])),
      );
      const { files, saved } = recordingFiles();
      mount({ rowActions: [SAVE] }, { server, routes, files });
      await clickFirst();
      await waitFor(() => expect(saved).toHaveLength(1));
      expect(saved[0]?.name).toBe('report.pdf');
    });

    it('a cut-off body saves nothing and shows the error', async () => {
      // moduleRoute refuses a body shorter than its Content-Length as a network error.
      const { server } = withModuleRoutes(sampleServer(), () => {
        throw new ApiError({ kind: 'network', status: 200, message: 'the answer was cut off' });
      });
      const { files, saved } = recordingFiles();
      mount({ rowActions: [SAVE] }, { server, routes, files });
      await clickFirst();
      await waitFor(() =>
        expect(screen.getByTestId('data-table-action-error').textContent).toBe(MESSAGES['blocks.moduleRoute.failed']),
      );
      expect(saved).toHaveLength(0);
    });

    it('a 4xx shows the error and saves nothing', async () => {
      const { server } = withModuleRoutes(sampleServer(), () =>
        moduleAnswer(404, { errors: [{ status: '404', code: 'FILE_GONE', detail: 'The file is gone.' }] }),
      );
      const { files, saved } = recordingFiles();
      mount({ rowActions: [SAVE] }, { server, routes, files });
      await clickFirst();
      await waitFor(() => expect(screen.getByTestId('data-table-action-error').textContent).toBe('The file is gone.'));
      expect(saved).toHaveLength(0);
    });

    it('a GET without save, or a save that is not a GET, shows no control', () => {
      const { server } = withModuleRoutes(sampleServer(), () => moduleAnswer(200, undefined));
      mount(
        {
          rowActions: [
            { ...SAVE, save: false, method: 'GET' },
            { ...SAVE, method: 'POST' },
          ],
        },
        { server, routes, files: recordingFiles().files },
      );
      expect(screen.queryByTestId('data-table-action')).toBeNull();
    });
  });

  it('row actions: a route the user may not call shows no control', () => {
    mount({
      rowActions: [
        {
          kind: 'moduleRoute',
          label: 'Delete',
          module: 'sample-files',
          route: 'file',
          method: 'DELETE',
          params: [['id']],
        },
      ],
    });
    expect(screen.queryByTestId('data-table-action')).toBeNull();
  });

  it('select writes the row key', () => {
    mount({ select: 'chosen' });
    const [first] = screen.getAllByTestId('data-table-select');
    fireEvent.click(first as HTMLElement);
    expect(first?.getAttribute('aria-pressed')).toBe('true');
    expect(screen.getAllByTestId('data-table-row')[0]?.getAttribute('aria-selected')).toBe('true');
  });
});
