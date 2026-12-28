/**
 * `kn.signature-input` through the shared core (kn-dev spec p2/45 R12–R19): the real WASM, the
 * record detail it signs in, the web host's `ink.render` (with a stand-in canvas: jsdom has none),
 * kn-files' routes answered by a recording `moduleRoute`, and the fake record API. The core's own
 * tests and fixtures cover the stroke model and the steps; these hold the DOM, the test ids, the
 * keyboard and the requests.
 */
import type { AnswerResult } from '@kn/ui-core';
import { act, fireEvent, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { blocksMessages } from '../messages.ts';
import { RecordDetailNode } from '../RecordDetail.tsx';
import { RecordFormNode } from '../RecordForm.tsx';
import { component, renderCoreView, viewRender } from '../testing/coreView.tsx';
import { id } from '../testing/fixtures.ts';
import { FakeBlocks, ROUTES, sampleServer } from '../testing/harness.tsx';
import { type ModuleCall, moduleAnswer, withModuleRoutes } from '../testing/moduleCalls.ts';
import { createViewRegistry } from '../view-runtime/registry.tsx';
import { clientHttp } from '../web/host.ts';
import { SignatureInputNode } from './SignatureInput.tsx';

const RECORD = id(1);
const STORE = 'https://store.example.com';
const PNG = new Blob([new Uint8Array([137, 80, 78, 71, 13, 10, 26, 10])], { type: 'image/png' });

const MESSAGES = {
  ...Object.fromEntries(Object.entries(blocksMessages).filter(([, value]) => typeof value === 'string')),
  'kn.signature-input.signed-by': 'Signed by {name} on {date}',
  'kn.signature-input.signed-on': 'Signed on {date}',
  'kn.signature-input.save-first': 'Save the record, then sign it',
  'kn.signature-input.upload-failed': 'The signature could not be sent. Sign again to retry.',
};

function manifest(canEdit = true) {
  return {
    messages: MESSAGES,
    principal: {
      id: 'u1',
      displayName: 'Alex Example',
      permissions: {
        objectPermissions: { tasks: { canRead: true, canCreate: true, canEdit, canDelete: canEdit } },
      },
    },
    moduleRoutes: [
      { module: 'kn-files', key: 'attachments', path: '/attachments', methods: ['GET', 'POST'] },
      { module: 'kn-files', key: 'attachment', path: '/attachments/*', methods: ['GET', 'DELETE'] },
      { module: 'kn-files', key: 'completions', path: '/attachments/*/completions', methods: ['POST'] },
      { module: 'kn-files', key: 'download-links', path: '/attachments/*/download-links', methods: ['POST'] },
    ],
    settings: { 'edge.connect-origins': [STORE] },
  };
}

function stored(name = 'signature-sig-20260115T090000Z.png') {
  return {
    data: {
      type: 'attachments',
      id: 'att-1',
      attributes: {
        status: 'STORED',
        name,
        sha256: 'a'.repeat(64),
        contentType: 'image/png',
        storedAt: '2026-01-15T09:00:00Z',
        createdBy: { type: 'user', id: 'u1' },
      },
    },
  };
}

function attachments(call: ModuleCall) {
  if (call.method === 'POST' && call.path.endsWith('/completions')) return moduleAnswer(200, stored());
  if (call.method === 'POST' && call.path.endsWith('/attachments')) {
    return moduleAnswer(201, {
      data: {
        type: 'attachments',
        id: 'att-1',
        attributes: { status: 'PENDING' },
        meta: {
          upload: {
            url: `${STORE}/bucket/t/a?X-Amz-Signature=s`,
            method: 'PUT',
            headers: {
              'Content-Type': 'application/octet-stream',
              'x-amz-checksum-sha256': 'qq==',
              'If-None-Match': '*',
            },
          },
        },
      },
    });
  }
  if (call.method === 'GET' && call.path.endsWith('/attachments/att-9')) {
    return moduleAnswer(200, { ...stored(), data: { ...stored().data, id: 'att-9' } });
  }
  return moduleAnswer(404, { errors: [{ status: '404', code: 'NOT_FOUND' }] });
}

function registry() {
  const base = createViewRegistry();
  const swap = (key: string, Component: unknown) => {
    const entry = base.get(key);
    if (entry === undefined) throw new Error(`${key} is not compiled`);
    return [key, { ...entry, Component: Component as never }] as const;
  };
  return new Map([
    ...base,
    swap('kn.signature-input', SignatureInputNode),
    swap('kn.record-detail', RecordDetailNode),
    swap('kn.record-form', RecordFormNode),
  ]);
}

const SIGNATURE = { label: 'Inspector signature', consent: 'I confirm the inspection.', field: 'details' };

function detail(props: Record<string, unknown> = SIGNATURE) {
  return {
    nodes: [
      component(
        'page',
        'kn.record-detail',
        { collection: 'tasks', id: RECORD },
        { slots: { body: [component('sig', 'kn.signature-input', props)] } },
      ),
    ],
  };
}

async function mount(
  options: {
    readonly definition?: Record<string, unknown>;
    readonly canEdit?: boolean;
    readonly upload?: () => Promise<AnswerResult>;
    readonly details?: unknown;
  } = {},
) {
  const definition = options.definition ?? detail();
  const base = sampleServer();
  if (options.details !== undefined) base.touch('tasks', RECORD, { details: options.details });
  const { server, moduleRoute } = withModuleRoutes(base, attachments);
  const api = clientHttp(server.client);
  const full = { schemaVersion: 1, state: {}, sources: {}, actions: {}, ...definition };
  const upload = vi.fn(options.upload ?? (() => Promise.resolve({ status: 200, headers: {} } as AnswerResult)));
  const renderInk = vi.fn(() => Promise.resolve(PNG));
  const view = await renderCoreView({
    definition,
    manifest: manifest(options.canEdit ?? true),
    context: { capabilities: ['ink'] },
    registry: registry(),
    wrap: (children) => <FakeBlocks server={base}>{children}</FakeBlocks>,
    host: {
      http: (effect, signal) =>
        effect.path === '/api/ui-views/acme.page/render'
          ? Promise.resolve({ status: 200, headers: {}, body: viewRender(full, 'acme.page', 'app') } as AnswerResult)
          : api(effect, signal),
      upload,
      renderInk,
    },
  });
  return { ...view, base, moduleRoute, upload, renderInk };
}

/** A pointer stroke across the middle of the pad. */
function draw(pad: HTMLElement) {
  fireEvent.pointerDown(pad, { clientX: 20, clientY: 100, pointerId: 1 });
  for (let step = 1; step <= 20; step++) {
    fireEvent.pointerMove(pad, { clientX: 20 + step * 28, clientY: 100 + (step % 2 ? 10 : -10), pointerId: 1 });
  }
  fireEvent.pointerUp(pad, { clientX: 580, clientY: 100, pointerId: 1 });
}

function bodyOf(call: ModuleCall | undefined): Record<string, unknown> {
  return typeof call?.body === 'string' ? JSON.parse(call.body) : {};
}

function patches(base: ReturnType<typeof sampleServer>) {
  return base.requests.filter((request) => request.method === 'PATCH');
}

beforeEach(() => {
  // jsdom has no PointerEvent and lays nothing out: the pad is 600 × 200.
  if (typeof window.PointerEvent === 'undefined') {
    class FakePointerEvent extends MouseEvent {
      readonly pointerId: number;
      constructor(type: string, init: PointerEventInit = {}) {
        super(type, init);
        this.pointerId = init.pointerId ?? 1;
      }
    }
    vi.stubGlobal('PointerEvent', FakePointerEvent);
  }
  vi.spyOn(HTMLElement.prototype, 'getBoundingClientRect').mockReturnValue({
    x: 0,
    y: 0,
    left: 0,
    top: 0,
    width: 600,
    height: 200,
    right: 600,
    bottom: 200,
    toJSON: () => ({}),
  } as DOMRect);
});

afterEach(() => {
  vi.restoreAllMocks();
  vi.unstubAllGlobals();
});

describe('kn.signature-input (view)', () => {
  it('a drawn signature is created, uploaded, completed and linked in the field', async () => {
    const harness = await mount();
    const pad = await screen.findByTestId('kn-signature-pad');
    expect(pad.getAttribute('role')).toBe('img');
    expect(pad).toHaveAccessibleName('Inspector signature');
    expect(pad).toHaveAccessibleDescription('I confirm the inspection.');
    expect(screen.getByTestId('kn-signature-sign')).toBeDisabled();
    draw(pad);
    await harness.settle();
    expect(pad.querySelectorAll('polyline')).toHaveLength(1);
    await userEvent.click(screen.getByTestId('kn-signature-sign'));
    await harness.settle();
    expect(harness.renderInk).toHaveBeenCalledTimes(1);
    const [ink] = harness.renderInk.mock.calls[0] as unknown as [Record<string, unknown>];
    expect(ink).toMatchObject({ width: 600, height: 200, scale: 2, background: '#ffffff' });
    const [create, complete] = harness.moduleRoute.mock.calls.map(([call]) => call);
    expect(create?.method).toBe('POST');
    expect(create?.path).toMatch(/\/modules\/kn-files\/attachments$/);
    const attributes = (bodyOf(create).data as { attributes: Record<string, unknown> }).attributes;
    expect(attributes).toMatchObject({ collection: 'tasks', record: RECORD, size: 8, declaredType: 'image/png' });
    expect(attributes.name).toMatch(/^signature-sig-\d{8}T\d{6}Z\.png$/);
    expect(attributes.sha256).toMatch(/^[0-9a-f]{64}$/);
    expect(harness.upload).toHaveBeenCalledTimes(1);
    const [url, headers] = harness.upload.mock.calls[0] as unknown as [string, Record<string, string>];
    expect(url).toBe(`${STORE}/bucket/t/a?X-Amz-Signature=s`);
    expect(headers).toEqual({
      'content-type': 'application/octet-stream',
      'x-amz-checksum-sha256': 'qq==',
      'if-none-match': '*',
    });
    expect(complete?.path).toMatch(/\/attachments\/att-1\/completions$/);
    await waitFor(() => expect(patches(harness.base)).not.toHaveLength(0));
    const [patch] = patches(harness.base);
    expect(patch?.headers.get('If-Match')).not.toBeNull();
    expect(patch?.body).toMatchObject({
      data: { attributes: { details: { attachment: 'att-1', sha256: 'a'.repeat(64), method: 'drawn' } } },
    });
    expect(await screen.findByTestId('kn-signature-current')).toHaveTextContent(/^Signed by Alex Example on /);
    expect(screen.getByTestId('kn-signature-pad').querySelectorAll('polyline')).toHaveLength(0);
  });

  it('a failed upload keeps the strokes and Sign retries', async () => {
    let first = true;
    const harness = await mount({
      upload: () => {
        const answer = first ? { status: 503, headers: {} } : { status: 200, headers: {} };
        first = false;
        return Promise.resolve(answer as AnswerResult);
      },
    });
    draw(await screen.findByTestId('kn-signature-pad'));
    await harness.settle();
    await userEvent.click(screen.getByTestId('kn-signature-sign'));
    await harness.settle();
    expect(screen.getByTestId('kn-signature-error')).toHaveTextContent(
      'The signature could not be sent. Sign again to retry.',
    );
    expect(screen.getByTestId('kn-signature-pad').querySelectorAll('polyline')).toHaveLength(1);
    expect(patches(harness.base)).toHaveLength(0);
    expect(screen.getByTestId('kn-signature-sign')).toBeEnabled();
    await userEvent.click(screen.getByTestId('kn-signature-sign'));
    await harness.settle();
    expect(harness.upload).toHaveBeenCalledTimes(2);
    await waitFor(() => expect(patches(harness.base)).toHaveLength(1));
    expect(screen.queryByTestId('kn-signature-error')).toBeNull();
    expect(await screen.findByTestId('kn-signature-current')).toHaveTextContent(/Signed by Alex Example/);
  });

  it('a typed signature signs with the keyboard only', async () => {
    const harness = await mount();
    const toggle = await screen.findByTestId('kn-signature-typed');
    expect(toggle).toHaveAttribute('aria-pressed', 'false');
    act(() => toggle.focus());
    await userEvent.keyboard('{Enter}');
    await harness.settle();
    expect(screen.getByTestId('kn-signature-typed')).toHaveAttribute('aria-pressed', 'true');
    const name = screen.getByRole('textbox', { name: /type your full name/i });
    await userEvent.type(name, 'Alex Example');
    await harness.settle();
    await userEvent.tab();
    act(() => screen.getByTestId('kn-signature-sign').focus());
    await userEvent.keyboard('{Enter}');
    await harness.settle();
    const [ink] = harness.renderInk.mock.calls[0] as unknown as [Record<string, unknown>];
    expect(ink).toMatchObject({ text: 'Alex Example' });
    expect(ink.strokes).toBeUndefined();
    await waitFor(() => expect(patches(harness.base)).not.toHaveLength(0));
    const [patch] = patches(harness.base);
    expect(patch?.body).toMatchObject({ data: { attributes: { details: { method: 'typed' } } } });
    expect(await screen.findByTestId('kn-signature-current')).toHaveTextContent(/Signed by Alex Example/);
  });

  it('a member without edit sees the signature read-only', async () => {
    const harness = await mount({
      canEdit: false,
      details: { attachment: 'att-9', sha256: 'a'.repeat(64), method: 'drawn' },
    });
    expect(await screen.findByTestId('kn-signature-current')).toHaveTextContent(/Signed by Alex Example/);
    expect(screen.queryByTestId('kn-signature-pad')).toBeNull();
    expect(screen.queryByTestId('kn-signature-sign')).toBeNull();
    expect(screen.queryByTestId('kn-signature-typed')).toBeNull();
    expect(harness.moduleRoute.mock.calls.map(([call]) => call.method)).toEqual(['GET']);
  });

  it('without a field, the newest signature of the node on the record is current', async () => {
    const harness = await mount({ definition: detail({ label: 'Sign here' }) });
    await harness.settle();
    const [list] = harness.moduleRoute.mock.calls.map(([call]) => call);
    expect(list?.method).toBe('GET');
    expect(list?.query).toEqual([
      ['filter[collection]', 'tasks'],
      ['filter[record]', RECORD],
      ['page[size]', '100'],
    ]);
  });

  it('in a create form it asks to save first', async () => {
    await mount({
      definition: {
        nodes: [
          component(
            'form',
            'kn.record-form',
            { collection: 'tasks', routes: ROUTES },
            { slots: { sections: [component('sig', 'kn.signature-input', { label: 'Sign' })] } },
          ),
        ],
      },
    });
    await waitFor(() => expect(screen.queryByTestId('kn-signature-status')).not.toBeNull());
    expect(screen.getByTestId('kn-signature-status')).toHaveTextContent('Save the record, then sign it');
    expect(screen.queryByTestId('kn-signature-pad')).toBeNull();
  });
});
