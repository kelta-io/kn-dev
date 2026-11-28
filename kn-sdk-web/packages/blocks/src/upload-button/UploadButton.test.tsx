import { I18nProvider } from '@kn/ui';
import { act, cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ModuleRouteRef } from '../module-route-button/redirect.ts';
import { FakeBlocks, sampleServer } from '../testing/harness.tsx';
import { type ModuleCall, moduleAnswer, withModuleRoutes } from '../testing/moduleCalls.ts';
import { MESSAGES } from '../testing/render.tsx';
import { StaticSources } from '../testing/sources.tsx';
import { UploadButton } from './UploadButton.tsx';
import { putFile, sha256Hex, uploadLink } from './upload.ts';

afterEach(() => {
  cleanup();
  vi.unstubAllGlobals();
});

const ROUTES: ModuleRouteRef[] = [
  { module: 'sample-files', key: 'attachments', path: '/attachments', methods: ['POST'] },
  { module: 'sample-files', key: 'completions', path: '/attachments/*/completions', methods: ['POST'] },
];
const HELLO_SHA = '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824';

function created(upload: Readonly<Record<string, unknown>>) {
  return moduleAnswer(201, { data: { type: 'attachments', id: 'att-1', attributes: {} }, meta: { upload } });
}

const LINK = {
  url: 'https://store.example.com/bucket/k?X-Amz-Signature=s',
  method: 'PUT',
  headers: {
    'Content-Type': 'text/plain',
    'x-amz-checksum-sha256': 'LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=',
    'If-None-Match': '*',
    Authorization: 'Bearer leak',
    Cookie: 'a=b',
    'Content-Length': '5',
  },
  maxBytes: 100,
};

function mount(answer: (call: ModuleCall) => ReturnType<typeof moduleAnswer>, routes = ROUTES) {
  const { server, moduleRoute } = withModuleRoutes(sampleServer(), answer);
  const onReread = vi.fn();
  render(
    <I18nProvider messages={MESSAGES}>
      <FakeBlocks server={server} moduleRoutes={routes}>
        <StaticSources sources={{}} onReread={onReread}>
          <UploadButton
            module="sample-files"
            route="attachments"
            complete="completions"
            type="attachments"
            label="Attach"
            attributes={{ collection: 'tasks', record: 'r-1' }}
          />
        </StaticSources>
      </FakeBlocks>
    </I18nProvider>,
  );
  return { moduleRoute, onReread, slug: server.client.slug };
}

async function choose(file: File): Promise<void> {
  await act(async () => {
    fireEvent.change(screen.getByTestId('upload-button-input'), { target: { files: [file] } });
  });
}

describe('kn.upload-button (kn-dev spec p4/16 G7)', () => {
  it('hash', async () => {
    expect(await sha256Hex(new Blob(['hello']))).toBe(HELLO_SHA);
  });

  it('only listed headers', async () => {
    const link = uploadLink({ meta: { upload: LINK } });
    expect(link?.headers).toEqual({
      'content-type': 'text/plain',
      'x-amz-checksum-sha256': 'LPJNul+wow4m6DsqxbninhsWHlwfp0JecwQzYpOLmCQ=',
      'if-none-match': '*',
    });
    // Not https, userinfo, another method: no link.
    expect(uploadLink({ meta: { upload: { ...LINK, url: 'http://store.example.com/k' } } })).toBeNull();
    expect(uploadLink({ meta: { upload: { ...LINK, url: 'https://u:p@store.example.com/k' } } })).toBeNull();
    expect(uploadLink({ meta: { upload: { ...LINK, method: 'POST' } } })).toBeNull();
    const fetchFn = vi.fn((_url: string, _init: RequestInit) => Promise.resolve(new Response(null, { status: 200 })));
    if (link === null) {
      throw new Error('no link');
    }
    expect(await putFile(link, new Blob(['hello']), fetchFn as unknown as typeof fetch)).toBe(true);
    const init = fetchFn.mock.calls[0]?.[1];
    expect(init).toMatchObject({
      method: 'PUT',
      credentials: 'omit',
      redirect: 'error',
      referrerPolicy: 'no-referrer',
    });
    expect(Object.keys(init?.headers as object).sort()).toEqual([
      'content-type',
      'if-none-match',
      'x-amz-checksum-sha256',
    ]);
  });

  it('complete call', async () => {
    const put = vi.fn((_url: string, _init: RequestInit) => Promise.resolve(new Response(null, { status: 200 })));
    vi.stubGlobal('fetch', put);
    const { moduleRoute, onReread, slug } = mount((call) =>
      call.path.endsWith('/completions')
        ? moduleAnswer(200, { data: { type: 'attachments', id: 'att-1', attributes: { status: 'STORED' } } })
        : created(LINK),
    );
    await choose(new File(['hello'], 'hello.txt', { type: 'text/plain; charset=utf-8' }));
    await waitFor(() => expect(onReread).toHaveBeenCalledTimes(1));
    const [create, complete] = moduleRoute.mock.calls.map(([call]) => call);
    expect(create?.method).toBe('POST');
    expect(create?.path).toBe(`/${slug}/modules/sample-files/attachments`);
    expect(JSON.parse(create?.body as string)).toEqual({
      data: {
        type: 'attachments',
        attributes: {
          collection: 'tasks',
          record: 'r-1',
          name: 'hello.txt',
          size: 5,
          declaredType: 'text/plain',
          sha256: HELLO_SHA,
        },
      },
    });
    expect(put).toHaveBeenCalledTimes(1);
    expect(put.mock.calls[0]?.[0]).toBe(LINK.url);
    expect(complete?.path).toBe(`/${slug}/modules/sample-files/attachments/att-1/completions`);
    expect(screen.getByTestId('upload-button-done').textContent).toBe('Uploaded hello.txt');
  });

  it('size cap', async () => {
    const put = vi.fn(() => Promise.resolve(new Response(null, { status: 200 })));
    vi.stubGlobal('fetch', put);
    const { moduleRoute } = mount(() => created({ ...LINK, maxBytes: 4 }));
    await choose(new File(['hello'], 'hello.txt'));
    await waitFor(() =>
      expect(screen.getByTestId('upload-button-error').textContent).toBe('This file is too large to upload here.'),
    );
    expect(put).not.toHaveBeenCalled();
    expect(moduleRoute).toHaveBeenCalledTimes(1);
  });

  it("a module's refusal shows its message, and a missing route shows no button", async () => {
    mount(() =>
      moduleAnswer(403, { errors: [{ status: '403', code: 'ATTACHMENT_PARENT_NOT_EDITABLE', detail: 'Read only.' }] }),
    );
    await choose(new File(['hello'], 'hello.txt'));
    await waitFor(() => expect(screen.getByTestId('upload-button-error').textContent).toBe('Read only.'));
    cleanup();
    mount(() => created(LINK), [ROUTES[0] as ModuleRouteRef]);
    expect(screen.queryByTestId('upload-button')).toBeNull();
  });
});
