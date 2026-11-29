// kn-dev spec p6/12 C30: `kn.documents` lists a record's documents, shows Generate PDF only with a
// usable template, sends one idempotency key per click, downloads through the API client and
// shows Delete only with DELETE_DOCUMENTS. The download goes through the host's `Files.save`
// (kn-dev spec ops/ui-portability R34).
import type { Files, FileToSave } from '@kn/blocks';
import { screen, waitFor, within } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { type ApiRequest, jsonApi, list, renderWithShell } from '../testing/shell.tsx';
import { DocumentsBlock, documentOf, pageImage } from './documents.tsx';
import { SHELL_VIEW_BLOCKS } from './shellBlocks.tsx';

const RECORD = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const DOC = '0190a8f2-0000-7d4e-8f5a-6b7c8d9e0f1b';
const USER = '0190a8f2-1111-7d4e-8f5a-6b7c8d9e0f1c';
const PNG = 'data:image/png;base64,iVBORw0KGgo=';

function documentResource(id = DOC, name = 'Invoice INV-1') {
  return {
    type: 'documents',
    id,
    attributes: {
      name,
      template: 'invoice',
      templateVersion: 1,
      collection: 'invoices',
      record: RECORD,
      pageCount: 2,
      viewerPages: 2,
      generatedBy: { type: 'user', id: USER },
      createdAt: '2026-11-24T10:00:00Z',
    },
    links: { self: `/acme/api/documents/${id}` },
  };
}

const option = (key: string, label: string) => ({
  type: 'document-template-options',
  id: key,
  attributes: { key, label, description: null },
});

function renderBlock(
  options: {
    readonly templates?: readonly ReturnType<typeof option>[];
    readonly system?: Readonly<Record<string, boolean>>;
    readonly documents?: readonly ReturnType<typeof documentResource>[];
    readonly files?: Files;
  } = {},
) {
  const documents = [...(options.documents ?? [documentResource()])];
  return renderWithShell(
    <DocumentsBlock
      testId="view-node-docs"
      nodeId="docs"
      slotIds={{}}
      dispatch={() => undefined}
      props={{ collection: 'invoices', record: RECORD }}
      slots={{}}
      on={{}}
      pending={false}
    />,
    {
      system: options.system ?? { GENERATE_DOCUMENTS: true, DELETE_DOCUMENTS: true },
      ...(options.files === undefined ? {} : { files: options.files }),
      api: {
        'GET /api/documents': () => list(documents, '/api/documents'),
        'GET /api/document-template-options': () =>
          list(options.templates ?? [option('invoice', 'Invoice')], '/api/document-template-options'),
        'GET /api/users': () =>
          list([{ type: 'users', id: USER, attributes: { email: 'ada@example.com' } }], '/api/users'),
        'POST /api/documents': (request) => {
          const key = (request.body as { data: { attributes: { idempotencyKey: string } } }).data.attributes
            .idempotencyKey;
          const created = documentResource(`0190a8f2-2222-7d4e-8f5a-${key.slice(-12).padStart(12, '0')}`, 'New');
          documents.unshift(created);
          return jsonApi(201, { data: created });
        },
        [`GET /api/documents/${DOC}/pages/1`]: () =>
          jsonApi(200, {
            data: {
              type: 'document-pages',
              id: `${DOC}-1`,
              attributes: { number: 1, width: 10, height: 10, image: PNG },
            },
          }),
        [`GET /api/documents/${DOC}/file`]: () =>
          new Response(new Uint8Array([0x25, 0x50, 0x44, 0x46]), {
            status: 200,
            headers: {
              'Content-Type': 'application/pdf',
              'Content-Disposition': `attachment; filename="Invoice.pdf"; filename*=UTF-8''Invoice%20INV-1.pdf`,
            },
          }),
        [`DELETE /api/documents/${DOC}`]: () => jsonApi(204),
      },
    },
  );
}

const posts = (requests: readonly ApiRequest[]) =>
  requests.filter((request) => request.method === 'POST' && request.path === '/api/documents');

describe('kn.documents', () => {
  beforeEach(() => {
    vi.spyOn(crypto, 'randomUUID').mockImplementation(
      (() => {
        let n = 0;
        return () => {
          n += 1;
          return `00000000-0000-4000-8000-${String(n).padStart(12, '0')}` as `${string}-${string}-${string}-${string}-${string}`;
        };
      })(),
    );
  });
  afterEach(() => vi.restoreAllMocks());

  it('lists the documents with their template, pages and author', async () => {
    const { requests } = renderBlock();
    const row = await screen.findByTestId('documents-row');
    expect(row).toHaveTextContent('Invoice INV-1');
    expect(row).toHaveTextContent('invoice · 2 pages');
    await waitFor(() => expect(row).toHaveTextContent('By ada@example.com'));
    const read = requests.find((request) => request.path === '/api/documents');
    expect(read?.query.get('filter[collection]')).toBe('invoices');
    expect(read?.query.get('filter[record]')).toBe(RECORD);
  });

  it('generate_shows_only_with_options', async () => {
    const none = renderBlock({ templates: [] });
    await screen.findByTestId('documents-row');
    await waitFor(() =>
      expect(none.requests.some((request) => request.path === '/api/document-template-options')).toBe(true),
    );
    expect(screen.queryByTestId('documents-generate')).toBeNull();
    none.unmount();

    // Without GENERATE_DOCUMENTS the options are never asked for.
    const denied = renderBlock({ system: {} });
    await screen.findByTestId('documents-row');
    expect(denied.requests.some((request) => request.path === '/api/document-template-options')).toBe(false);
    expect(screen.queryByTestId('documents-generate')).toBeNull();
    denied.unmount();

    // Several templates open a picker.
    const several = renderBlock({ templates: [option('invoice', 'Invoice'), option('quote', 'Quote')] });
    await several.user.click(await screen.findByTestId('documents-generate'));
    const picker = await screen.findByTestId('documents-picker');
    await several.user.click(within(picker).getByRole('button', { name: 'Quote' }));
    await waitFor(() => expect(posts(several.requests)).toHaveLength(1));
    expect(posts(several.requests)[0]?.body).toMatchObject({
      data: { type: 'documents', attributes: { template: 'quote', collection: 'invoices', record: RECORD } },
    });
  });

  it('generate_sends_one_key_per_click', async () => {
    const { user, requests } = renderBlock();
    const generate = await screen.findByTestId('documents-generate');
    await user.click(generate);
    await screen.findByTestId('documents-viewer');
    await user.keyboard('{Escape}');
    await waitFor(() => expect(screen.queryByTestId('documents-viewer')).toBeNull());
    await user.click(screen.getByTestId('documents-generate'));
    await waitFor(() => expect(posts(requests)).toHaveLength(2));
    const keys = posts(requests).map(
      (request) =>
        (request.body as { data: { attributes: { idempotencyKey: string } } }).data.attributes.idempotencyKey,
    );
    expect(keys[0]).toMatch(/^[A-Za-z0-9_.:-]{1,200}$/);
    expect(new Set(keys).size).toBe(2);
  });

  it('download goes through Files.save', async () => {
    const saved: FileToSave[] = [];
    const files: Files = {
      pick: async () => [],
      save: async (file) => {
        saved.push(file);
      },
    };
    const created = vi.fn();
    Object.assign(URL, { createObjectURL: created });
    const { user, requests } = renderBlock({ files });
    await user.click(await screen.findByRole('button', { name: 'View Invoice INV-1' }));
    const viewer = await screen.findByTestId('documents-viewer');
    expect(await within(viewer).findByTestId('documents-page')).toHaveAttribute('src', PNG);
    await user.click(within(viewer).getByTestId('documents-download'));
    await waitFor(() => expect(saved).toHaveLength(1));
    const file = requests.find((request) => request.path === `/api/documents/${DOC}/file`);
    expect(file?.method).toBe('GET');
    expect(file?.accept).toBe('application/pdf');
    expect(saved[0]?.name).toBe('Invoice INV-1.pdf');
    expect(saved[0]?.type).toBe('application/pdf');
    expect(saved[0]?.data).toEqual(new Uint8Array([0x25, 0x50, 0x44, 0x46]));
    expect(created).not.toHaveBeenCalled();
  });

  it('delete_shows_only_with_the_permission', async () => {
    const denied = renderBlock({ system: { GENERATE_DOCUMENTS: true } });
    await screen.findByTestId('documents-row');
    expect(screen.queryByTestId('documents-delete')).toBeNull();
    denied.unmount();

    const { user, requests } = renderBlock();
    await user.click(await screen.findByTestId('documents-delete'));
    await user.click(await screen.findByRole('button', { name: 'Delete' }));
    await waitFor(() =>
      expect(requests.some((request) => request.method === 'DELETE' && request.path === `/api/documents/${DOC}`)).toBe(
        true,
      ),
    );
  });

  it('shows a page image only as an inline PNG', () => {
    expect(pageImage(PNG)).toBe(PNG);
    expect(pageImage('https://example.com/a.png')).toBeNull();
    expect(pageImage('data:image/svg+xml;base64,PHN2Zz4=')).toBeNull();
    expect(documentOf({ id: 'x' })).toMatchObject({ name: '', pageCount: 0, generatedBy: null });
  });

  it('is a shell view block with its compiled contract', () => {
    expect(SHELL_VIEW_BLOCKS.find((entry) => entry.key === 'kn.documents')).toMatchObject({
      version: '1.0.0',
      bundle: null,
    });
  });
});
