/** `kn.upload-button` in a view, through the shared core (kn-dev spec p4/16 G7, p2/46 R25). */
import type { AnswerResult } from '@kn/ui-core';
import { fireEvent, screen } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { bodyOf, moduleAnswer, moduleHttp } from '../module-route-button/coreModules.ts';
import { component, renderCoreView } from '../testing/coreView.tsx';
import type { ModuleCall } from '../testing/moduleCalls.ts';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { UploadPickContext } from './pick.ts';
import { UploadButtonNode } from './UploadButton.tsx';

const HELLO_SHA = '2cf24dba5fb0a30e26e83b2ac5b9e29e1b161e5c1fa7425e73043362938b9824';

const MANIFEST = {
  messages: {
    'blocks.upload.done': 'Uploaded {name}',
    'blocks.upload.failed': 'Upload failed',
    'blocks.upload.tooLarge': 'Too large',
  },
  moduleRoutes: [
    { module: 'sample-files', key: 'attachments', path: '/attachments', methods: ['POST'] },
    { module: 'sample-files', key: 'completions', path: '/attachments/*/completions', methods: ['POST'] },
  ],
  settings: { 'edge.connect-origins': ['https://store.example.com'] },
};

const PROPS = {
  module: 'sample-files',
  route: 'attachments',
  complete: 'completions',
  type: 'attachments',
  label: 'Attach',
  attributes: { collection: 'tasks', record: 'r-1' },
};

const LINK = {
  url: 'https://store.example.com/bucket/k?X-Amz-Signature=s',
  method: 'PUT',
  headers: { 'Content-Type': 'text/plain', Authorization: 'Bearer leak', Cookie: 'a=b' },
  maxBytes: 100,
};

function registry() {
  const base = createViewRegistry();
  const entry = base.get('kn.upload-button');
  if (entry === undefined) throw new Error('kn.upload-button is not compiled');
  return new Map([...base, ['kn.upload-button', { ...entry, Component: UploadButtonNode as never }]]);
}

const hello = () => new File(['hello'], 'hello.txt', { type: 'text/plain' });

function answers(link: Readonly<Record<string, unknown>> = LINK) {
  return (call: ModuleCall) =>
    call.path.endsWith('/completions')
      ? moduleAnswer(200, { data: { type: 'attachments', id: 'att-1' } })
      : moduleAnswer(201, { data: { type: 'attachments', id: 'att-1', attributes: {} }, meta: { upload: link } });
}

async function mount(
  options: {
    readonly props?: Record<string, unknown>;
    readonly answer?: (call: ModuleCall) => ReturnType<typeof moduleAnswer>;
    readonly picked?: () => readonly File[];
    readonly offer?: boolean;
  } = {},
) {
  const definition = { nodes: [component('up', 'kn.upload-button', { ...PROPS, ...options.props })] };
  const modules = moduleHttp(definition, options.answer ?? answers());
  const upload = vi.fn((_url: string, _headers: Readonly<Record<string, string>>, _file: Blob) =>
    Promise.resolve({ status: 200, headers: {} } as AnswerResult),
  );
  // The web bridge: what the block's own chooser offered answers the next pick.
  let offered: readonly File[] = [];
  const pickFiles = vi.fn(() => {
    const files = options.offer === true ? offered : (options.picked ?? (() => [hello()]))();
    offered = [];
    return Promise.resolve(files);
  });
  const view = await renderCoreView({
    definition,
    manifest: MANIFEST,
    registry: registry(),
    host: { http: modules.http, pickFiles, upload },
    ...(options.offer === true
      ? {
          wrap: (children) => (
            <UploadPickContext.Provider
              value={(files) => {
                offered = files;
              }}
            >
              {children}
            </UploadPickContext.Provider>
          ),
        }
      : {}),
  });
  return { ...view, calls: modules.calls, upload, pickFiles };
}

describe('kn.upload-button (view)', () => {
  it('creates with the hash, puts the bytes with the listed headers only, completes', async () => {
    const harness = await mount();
    await userEvent.click(await screen.findByTestId('view-node-up-upload'));
    await harness.settle();
    expect(harness.pickFiles).toHaveBeenCalledTimes(1);
    const [create, complete] = harness.calls;
    expect(create?.path).toBe('/example/modules/sample-files/attachments');
    expect(bodyOf(create)).toEqual({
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
    expect(harness.upload).toHaveBeenCalledTimes(1);
    const [url, headers] = harness.upload.mock.calls[0] ?? [];
    expect(url).toBe(LINK.url);
    expect(headers).toEqual({ 'content-type': 'text/plain' });
    expect(complete?.path).toBe('/example/modules/sample-files/attachments/att-1/completions');
    expect((await screen.findByTestId('view-node-up-upload-done')).textContent).toBe('Uploaded hello.txt');
  });

  it("the block's own chooser hands its file to the host", async () => {
    const harness = await mount({ offer: true });
    fireEvent.change(await screen.findByTestId('view-node-up-upload-input'), { target: { files: [hello()] } });
    await harness.settle();
    expect(harness.pickFiles).toHaveBeenCalledTimes(1);
    expect(harness.upload).toHaveBeenCalledTimes(1);
    expect(screen.getByTestId('view-node-up-upload-done').textContent).toBe('Uploaded hello.txt');
  });

  it('refuses a file over maxBytes before any byte is sent', async () => {
    const harness = await mount({ answer: answers({ ...LINK, maxBytes: 3 }) });
    await userEvent.click(await screen.findByTestId('view-node-up-upload'));
    await harness.settle();
    expect(harness.upload).not.toHaveBeenCalled();
    expect(screen.getByTestId('view-node-up-upload-error').textContent).toBe('Too large');
  });

  it('a cancelled pick sends nothing', async () => {
    const harness = await mount({ picked: () => [] });
    await userEvent.click(await screen.findByTestId('view-node-up-upload'));
    await harness.settle();
    expect(harness.calls).toHaveLength(0);
    expect(screen.getByTestId('view-node-up-upload')).toBeEnabled();
  });

  it('draws nothing when a route is not listed', async () => {
    await mount({ props: { complete: 'gone' } });
    expect(screen.queryByTestId('view-node-up-upload')).toBeNull();
  });
});
