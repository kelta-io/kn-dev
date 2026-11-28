// Kn-dev spec ops/ui-portability R23: a redirect answer leaves through the host's
// `openExternal`, after the block's own checks (spec p4/12 C20); nothing reaches the host for a
// URL those checks refuse, and the block never touches `window.location`.
import type { ApiClient } from '@kn/sdk';
import { cleanup, fireEvent, render, screen, waitFor } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import type { ExternalTarget } from '../context.tsx';
import { sampleServer } from '../testing/harness.tsx';
import { MESSAGES } from '../testing/render.tsx';
import { Mounted } from './mount.tsx';
import type { ModuleRouteRef } from './redirect.ts';

const ROUTE: ModuleRouteRef = {
  module: 'acc-billing',
  key: 'checkout-sessions',
  path: '/checkout-sessions',
  methods: ['POST'],
  answer: { kind: 'redirect', hosts: ['pay.example.com'] },
};

function redirect(url: unknown): Awaited<ReturnType<ApiClient['moduleRoute']>> {
  const bytes = new TextEncoder().encode(
    JSON.stringify({ data: { type: 'redirects', id: 's1', attributes: { url } } }),
  );
  return { status: 200, headers: new Headers(), body: bytes.buffer as ArrayBuffer, requestId: null };
}

function mount(url: unknown) {
  const server = sampleServer();
  const openExternal = vi.fn<(target: ExternalTarget) => void>();
  const client: ApiClient = {
    ...server.client,
    slug: server.client.slug,
    moduleRoute: () => Promise.resolve(redirect(url)),
  };
  render(
    <Mounted
      server={server}
      client={client}
      messages={MESSAGES}
      routes={[ROUTE]}
      openExternal={openExternal}
      props={{ module: 'acc-billing', route: 'checkout-sessions', label: 'Subscribe', type: 'checkout-sessions' }}
    />,
  );
  return openExternal;
}

afterEach(cleanup);

describe('ModuleRouteButton', () => {
  it('a redirect answer calls openExternal', async () => {
    const openExternal = mount('https://pay.example.com/c/1');
    fireEvent.click(screen.getByTestId('module-route-button'));
    await waitFor(() => expect(openExternal).toHaveBeenCalledTimes(1));
    // The page is leaving through the host: the URL as checked, in this page.
    expect(openExternal).toHaveBeenCalledWith({ url: 'https://pay.example.com/c/1', newTab: false });
    expect(screen.getByTestId('module-route-button')).toBeDisabled();
  });

  it('a refused URL never reaches openExternal', async () => {
    for (const url of ['https://evil.example.net/c/1', 'http://pay.example.com/c/1', 'javascript:alert(1)']) {
      const openExternal = mount(url);
      fireEvent.click(screen.getByTestId('module-route-button'));
      await screen.findByTestId('module-route-button-error');
      expect(openExternal, url).not.toHaveBeenCalled();
      cleanup();
    }
  });
});
