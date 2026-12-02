import { createApiClient } from '@kn/sdk';
import type { HttpEffect } from '@kn/ui-core';
import { describe, expect, it, vi } from 'vitest';
import { clientHttp } from './host.ts';

function client(status: number, body: unknown) {
  const fetch = vi.fn(
    async () => new Response(JSON.stringify(body), { status, headers: { 'Content-Type': 'application/vnd.api+json' } }),
  );
  return createApiClient({ slug: 'acme', origin: 'https://app.example.com', timeoutMs: () => 1000, fetch });
}

function get(path: string, query: [string, string][] = []): HttpEffect {
  return { kind: 'http', id: 'e1', method: 'GET', path, query, headers: {}, timeoutMs: 1000 } as HttpEffect;
}

describe('clientHttp', () => {
  it('shows a 2xx GET to onRead before answering the core', async () => {
    const body = { data: [{ type: 'collection-definitions', id: 'a', attributes: { name: 'a' } }] };
    const onRead = vi.fn();
    const http = clientHttp(client(200, body), onRead);
    const answer = await http(
      get('/api/collection-definitions', [['filter[name][in]', 'a']]),
      new AbortController().signal,
    );
    expect(onRead).toHaveBeenCalledWith('/api/collection-definitions', [['filter[name][in]', 'a']], body);
    expect(answer).toMatchObject({ status: 200, body });
  });

  it('does not show a failed read, and a throwing onRead does not fail the answer', async () => {
    const onRead = vi.fn();
    await clientHttp(client(404, { errors: [{ status: '404' }] }), onRead)(
      get('/api/things/x'),
      new AbortController().signal,
    );
    expect(onRead).not.toHaveBeenCalled();
    const throwing = clientHttp(client(200, { data: [] }), () => {
      throw new Error('cache');
    });
    expect(await throwing(get('/api/things'), new AbortController().signal)).toMatchObject({ status: 200 });
  });
});
