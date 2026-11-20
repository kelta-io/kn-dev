// `kn-files.attachments` against fake module routes and a fake store (kn-dev spec p6/04 C15): the
// upload sends the exact file with exactly the three headers of `meta.upload` and no cookie, then
// completes; a `403 ATTACHMENT_PARENT_NOT_EDITABLE` hides the upload and delete controls.
import type { ModuleRouteRequest } from '@kn/sdk';
import type { ModuleComponentProps } from '@kn/shell-api';
import { fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';

const routes = vi.hoisted(() => ({
  answer: (_request: ModuleRouteRequest): { status: number; body: unknown } => ({ status: 200, body: { data: [] } }),
  calls: [] as ModuleRouteRequest[],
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
      body: body === null ? new ArrayBuffer(0) : new TextEncoder().encode(JSON.stringify(body)).buffer,
      requestId: null,
    };
  },
}));

vi.mock('@kn/sdk/react', () => ({ useApi: () => client }));
vi.mock('@kn/shell-api', () => ({
  registerComponent: (key: string, value: unknown) => ({ key, kind: 'block', value }),
}));

const { Attachments } = await import('./Attachments.tsx');

const BASE = '/acme/modules/kn-files';
const ID = '01936f3e-0000-7000-8000-000000000001';
const UPLOAD_URL = 'https://files.example-store.test/t/x/01936f3e?X-Amz-Signature=abc';

const props = (values: Record<string, unknown> = { collection: 'tickets', record: 'r1' }): ModuleComponentProps => ({
  testId: 'view-node-files',
  nodeId: 'files',
  storageKey: 'k',
  props: values,
  slots: {},
  on: {},
  pending: false,
});

const attachment = (id: string, name: string, status = 'STORED') => ({
  type: 'attachments',
  id,
  attributes: {
    collection: 'tickets',
    record: 'r1',
    name,
    size: 2048,
    declaredType: 'text/plain',
    sha256: 'a'.repeat(64),
    contentType: 'text/plain',
    status,
    createdBy: { type: 'users', id: 'u1' },
    createdAt: '2026-11-19T12:00:00Z',
    storedAt: status === 'STORED' ? '2026-11-19T12:00:05Z' : null,
  },
});

const created = {
  status: 201,
  body: {
    data: attachment(ID, 'notes.txt', 'PENDING'),
    meta: {
      upload: {
        url: UPLOAD_URL,
        method: 'PUT',
        headers: {
          'Content-Type': 'application/octet-stream',
          'Content-Length': '5',
          'x-amz-checksum-sha256': 'LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=',
          'If-None-Match': '*',
        },
        expiresAt: '2026-11-19T12:05:00Z',
      },
    },
  },
};

const choose = (file: File): void => {
  fireEvent.change(screen.getByTestId('kn-files-upload'), { target: { files: [file] } });
};

beforeEach(() => {
  routes.calls = [];
  routes.answer = () => ({ status: 200, body: { data: [] } });
});

afterEach(() => {
  vi.unstubAllGlobals();
});

describe('kn-files.attachments', () => {
  it('lists the record attachments as text', async () => {
    routes.answer = () => ({ status: 200, body: { data: [attachment(ID, '<img src=x onerror=alert(1)>.png')] } });
    const { container } = render(<Attachments {...props()} />);
    const row = await screen.findByTestId('kn-files-attachment-row');
    expect(row).toHaveTextContent('<img src=x onerror=alert(1)>.png');
    expect(row).toHaveTextContent('2.0 KB');
    expect(container.querySelector('img')).toBeNull();
    const call = routes.calls[0];
    expect(call?.method).toBe('GET');
    expect(call?.path).toBe(`${BASE}/attachments`);
    expect(call?.query).toEqual([
      ['filter[collection]', 'tickets'],
      ['filter[record]', 'r1'],
      ['page[size]', '100'],
    ]);
  });

  it('uploads_with_the_given_headers', async () => {
    const put = vi.fn(async (_url: string, _init: RequestInit) => new Response(null, { status: 200 }));
    vi.stubGlobal('fetch', put);
    routes.answer = (request) => {
      if (request.method === 'POST' && request.path === `${BASE}/attachments`) {
        return created;
      }
      if (request.method === 'POST' && request.path === `${BASE}/attachments/${ID}/completions`) {
        return { status: 200, body: { data: attachment(ID, 'notes.txt') } };
      }
      return { status: 200, body: { data: [] } };
    };
    render(<Attachments {...props()} />);
    await screen.findByTestId('kn-files-empty');
    const file = new File(['hello'], 'notes.txt', { type: 'Text/Plain; charset=utf-8' });
    choose(file);
    await waitFor(() =>
      expect(routes.calls.some((call) => call.path === `${BASE}/attachments/${ID}/completions`)).toBe(true),
    );

    const create = routes.calls.find((call) => call.method === 'POST' && call.path === `${BASE}/attachments`);
    expect(create?.headers).toEqual({
      accept: 'application/vnd.api+json',
      'content-type': 'application/vnd.api+json',
    });
    expect(JSON.parse(String(create?.body))).toEqual({
      data: {
        type: 'attachments',
        attributes: {
          collection: 'tickets',
          record: 'r1',
          name: 'notes.txt',
          size: 5,
          declaredType: 'text/plain',
          sha256: '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824',
        },
      },
    });

    expect(put).toHaveBeenCalledTimes(1);
    const [url, init] = put.mock.calls[0] ?? [];
    expect(url).toBe(UPLOAD_URL);
    expect(init?.method).toBe('PUT');
    expect(init?.credentials).toBe('omit');
    expect(init?.body).toBe(file);
    expect(init?.headers).toEqual({
      'Content-Type': 'application/octet-stream',
      'x-amz-checksum-sha256': 'LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=',
      'If-None-Match': '*',
    });

    // The completion comes after the upload, with no body.
    const order = routes.calls.map((call) => `${call.method} ${call.path}`);
    expect(order.indexOf(`POST ${BASE}/attachments/${ID}/completions`)).toBeGreaterThan(
      order.indexOf(`POST ${BASE}/attachments`),
    );
    const completion = routes.calls.find((call) => call.path === `${BASE}/attachments/${ID}/completions`);
    expect(completion?.body).toBeUndefined();
    // The list loads again after completion.
    await waitFor(() => expect(routes.calls.filter((call) => call.method === 'GET')).toHaveLength(2));
  });

  it('hides_controls_on_403', async () => {
    const put = vi.fn(async () => new Response(null, { status: 200 }));
    vi.stubGlobal('fetch', put);
    routes.answer = (request) =>
      request.method === 'POST'
        ? {
            status: 403,
            body: {
              errors: [
                { status: '403', code: 'ATTACHMENT_PARENT_NOT_EDITABLE', detail: 'You cannot edit this record.' },
              ],
            },
          }
        : { status: 200, body: { data: [attachment(ID, 'report.pdf')] } };
    render(<Attachments {...props()} />);
    await screen.findByTestId('kn-files-attachment-row');
    expect(screen.getByTestId('kn-files-delete')).toBeInTheDocument();
    choose(new File(['hello'], 'notes.txt', { type: 'text/plain' }));
    await waitFor(() => expect(screen.queryByTestId('kn-files-upload')).toBeNull());
    expect(screen.queryByTestId('kn-files-delete')).toBeNull();
    expect(screen.queryByTestId('kn-files-error')).toBeNull();
    // The list stays, and download stays offered.
    expect(screen.getByTestId('kn-files-attachment-row')).toHaveTextContent('report.pdf');
    expect(screen.getByTestId('kn-files-download')).toBeInTheDocument();
    expect(put).not.toHaveBeenCalled();
  });

  it('refuses a file over 2 GiB before any request', async () => {
    render(<Attachments {...props()} />);
    await screen.findByTestId('kn-files-empty');
    const calls = routes.calls.length;
    const file = new File(['x'], 'big.iso');
    Object.defineProperty(file, 'size', { value: 2 * 1024 ** 3 + 1 });
    choose(file);
    expect(await screen.findByTestId('kn-files-error')).toHaveTextContent('module.kn-files.too-large');
    expect(routes.calls).toHaveLength(calls);
  });

  it('shows another error as its detail', async () => {
    routes.answer = (request) =>
      request.method === 'POST'
        ? {
            status: 422,
            body: {
              errors: [
                { status: '422', code: 'ATTACHMENT_TYPE_NOT_ALLOWED', detail: 'This file type is not allowed.' },
              ],
            },
          }
        : { status: 200, body: { data: [] } };
    render(<Attachments {...props()} />);
    await screen.findByTestId('kn-files-empty');
    choose(new File(['hello'], 'run.exe', { type: 'application/x-msdownload' }));
    expect(await screen.findByTestId('kn-files-error')).toHaveTextContent('This file type is not allowed.');
    expect(screen.getByTestId('kn-files-upload')).toBeInTheDocument();
  });

  it('deletes after a confirm', async () => {
    routes.answer = (request) =>
      request.method === 'DELETE'
        ? { status: 204, body: null }
        : { status: 200, body: { data: [attachment(ID, 'a.pdf')] } };
    render(<Attachments {...props()} />);
    fireEvent.click(await screen.findByTestId('kn-files-delete'));
    expect(routes.calls.some((call) => call.method === 'DELETE')).toBe(false);
    fireEvent.click(screen.getByTestId('kn-files-confirm-delete'));
    await waitFor(() => expect(routes.calls.some((call) => call.method === 'DELETE')).toBe(true));
    expect(routes.calls.find((call) => call.method === 'DELETE')?.path).toBe(`${BASE}/attachments/${ID}`);
  });

  it('navigates to a download link only when it is a web URL', async () => {
    const assign = vi.fn();
    vi.stubGlobal('location', { ...window.location, assign });
    let url = 'javascript:alert(1)';
    routes.answer = (request) =>
      request.method === 'POST'
        ? {
            status: 201,
            body: { data: { type: 'attachment-download-links', id: 'l1', attributes: { url, expiresAt: 'x' } } },
          }
        : { status: 200, body: { data: [attachment(ID, 'a.pdf')] } };
    render(<Attachments {...props()} />);
    fireEvent.click(await screen.findByTestId('kn-files-download'));
    expect(await screen.findByTestId('kn-files-error')).toHaveTextContent('module.kn-files.error');
    expect(assign).not.toHaveBeenCalled();
    url = 'https://files.example-store.test/t/x/a?X-Amz-Signature=def';
    fireEvent.click(screen.getByTestId('kn-files-download'));
    await waitFor(() => expect(assign).toHaveBeenCalledWith(url));
    expect(routes.calls.at(-1)?.path).toBe(`${BASE}/attachments/${ID}/download-links`);
  });
});
