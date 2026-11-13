// Module route calls through the bridge (kn-dev spec p4/14 C15): the path grammar before any
// request, the URL built with the ref's module id, the headers in and out, a module's 401 as a
// status with the session kept, and each reply code.
import { type ApiSession, createApiClient } from '@kn/sdk';
import { describe, expect, it, vi } from 'vitest';
import { type CallReply, type CallRequest, createCallRunner, isModulePath, modulePath } from './calls.ts';

const ORIGIN = 'https://app.example';

function session(token = 'access-token-value') {
  const value: ApiSession = {
    accessToken: vi.fn(() => token),
    refresh: vi.fn(async () => true),
    unauthorized: vi.fn(),
  };
  return value;
}

function runner(fetchImpl: (url: string, init: RequestInit) => Promise<Response>, apiSession?: ApiSession) {
  const fetch = vi.fn(fetchImpl);
  const client = createApiClient({
    slug: 'acme',
    origin: ORIGIN,
    timeoutMs: () => 5_000,
    fetch: fetch as unknown as typeof globalThis.fetch,
    now: () => 0,
    ...(apiSession === undefined ? {} : { session: apiSession }),
  });
  return { calls: createCallRunner(client, 'acme', 'acc-example'), fetch };
}

const request = (over: Partial<CallRequest> = {}): CallRequest => ({
  id: 1,
  method: 'GET',
  path: '/series',
  query: [],
  headers: {},
  ...over,
});

/** Starts `call` and resolves with its one reply. */
const answer = (calls: ReturnType<typeof runner>['calls'], call: CallRequest) =>
  new Promise<CallReply>((resolve) => calls.start(call, resolve));

const decode = (buffer: ArrayBuffer): string => new TextDecoder().decode(buffer);

describe('module route calls', () => {
  it.each([
    [''],
    ['series'],
    ['//series'],
    ['/series/'],
    ['/./series'],
    ['/a/../series'],
    ['/a/..'],
    ['/a%2fb'],
    ['/a%2Fb'],
    ['/a%5cb'],
    ['/a%2e%2e'],
    ['/%2E'],
    ['/a?b=1'],
    ['/a#b'],
    ['/a\\b'],
    ['/a\u0000b'],
    ['/a b'],
    [`/${'a'.repeat(1024)}`],
  ])('%j is BRIDGE_NOT_ALLOWED before any request', async (path) => {
    const { calls, fetch } = runner(async () => new Response('x'), session());
    expect(isModulePath(path)).toBe(false);
    expect(await answer(calls, request({ path }))).toEqual({
      ok: false,
      error: { code: 'BRIDGE_NOT_ALLOWED', detail: expect.any(String) },
    });
    expect(fetch).not.toHaveBeenCalled();
  });

  it("builds the URL with the ref's module id, / as the bare prefix and the query as pairs in order", async () => {
    const { calls, fetch } = runner(async () => new Response('ok'), session());
    expect(modulePath('acme', 'acc-example', '/')).toBe('/acme/modules/acc-example');
    await answer(calls, request({ path: '/' }));
    await answer(
      calls,
      request({
        id: 2,
        path: '/a/b:c@d/%41',
        query: [
          ['b', 'x y'],
          ['a', '1&2=3'],
        ],
      }),
    );
    expect(fetch.mock.calls.map(([url]) => url)).toEqual([
      `${ORIGIN}/acme/modules/acc-example`,
      `${ORIGIN}/acme/modules/acc-example/a/b:c@d/%41?b=x%20y&a=1%262%3D3`,
    ]);
  });

  it('passes the three request headers and returns only the four answer headers, the body as an ArrayBuffer', async () => {
    const { calls, fetch } = runner(
      async () =>
        new Response('{"ok":true}', {
          status: 201,
          headers: {
            'Content-Type': 'application/json',
            'Content-Disposition': 'inline',
            'Content-Language': 'en',
            'Retry-After': '5',
            ETag: '"x"',
            'Set-Cookie': 'a=b',
            'X-Request-Id': 'r1',
          },
        }),
      session(),
    );
    const reply = await answer(
      calls,
      request({
        method: 'POST',
        headers: { 'content-type': 'application/json', accept: 'application/json', 'idempotency-key': 'k1' },
        body: '{"a":1}',
      }),
    );
    const init = fetch.mock.calls[0]?.[1] as RequestInit;
    const sent = new Headers(init.headers);
    expect([...sent.keys()].sort()).toEqual(['accept', 'authorization', 'content-type', 'idempotency-key']);
    expect(init.credentials).toBe('omit');
    expect(reply.ok).toBe(true);
    if (reply.ok) {
      expect(reply.result.status).toBe(201);
      expect(reply.result.headers).toEqual({
        'content-type': 'application/json',
        'content-disposition': 'inline',
        'content-language': 'en',
        'retry-after': '5',
      });
      expect(reply.result.body).toBeInstanceOf(ArrayBuffer);
      expect(decode(reply.result.body)).toBe('{"ok":true}');
    }
  });

  it("a module's 401 reaches the frame as a status: no refresh, no resend, the session kept", async () => {
    const apiSession = session();
    const { calls, fetch } = runner(async () => new Response('no', { status: 401 }), apiSession);
    const reply = await answer(calls, request({ method: 'POST', body: 'x' }));
    expect(reply).toMatchObject({ ok: true, result: { status: 401 } });
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(apiSession.refresh).not.toHaveBeenCalled();
    expect(apiSession.unauthorized).not.toHaveBeenCalled();
  });

  it('BRIDGE_BUSY past four calls in flight', async () => {
    const { calls } = runner(() => new Promise<Response>(() => {}), session());
    for (let id = 1; id <= 4; id += 1) {
      calls.start(request({ id }), () => {
        throw new Error('no reply expected');
      });
    }
    expect(await answer(calls, request({ id: 5 }))).toMatchObject({ ok: false, error: { code: 'BRIDGE_BUSY' } });
    calls.close();
  });

  it('BRIDGE_TOO_LARGE for an answer over the limit', async () => {
    const { calls } = runner(
      async () => new Response('x', { headers: { 'Content-Length': String(4_194_305) } }),
      session(),
    );
    expect(await answer(calls, request())).toMatchObject({ ok: false, error: { code: 'BRIDGE_TOO_LARGE' } });
  });

  it('BRIDGE_UNSUPPORTED for a stream answer, which is aborted', async () => {
    let signal: AbortSignal | undefined;
    const { calls } = runner(async (_url, init) => {
      signal = init.signal ?? undefined;
      return new Response('data: 1\n\n', { headers: { 'Content-Type': 'text/event-stream; charset=utf-8' } });
    }, session());
    expect(await answer(calls, request())).toMatchObject({ ok: false, error: { code: 'BRIDGE_UNSUPPORTED' } });
    expect(signal?.aborted).toBe(true);
  });

  it('NETWORK for a failed fetch', async () => {
    const { calls } = runner(async () => {
      throw new TypeError('Failed to fetch');
    }, session());
    expect(await answer(calls, request())).toMatchObject({ ok: false, error: { code: 'NETWORK' } });
  });

  it('SESSION_ENDED when signed out: nothing is sent', async () => {
    const { calls, fetch } = runner(async () => new Response('x'));
    expect(await answer(calls, request())).toMatchObject({ ok: false, error: { code: 'SESSION_ENDED' } });
    expect(fetch).not.toHaveBeenCalled();
  });

  it('cancel aborts the call, and neither the call nor the cancel gets a reply', async () => {
    let signal: AbortSignal | undefined;
    const { calls } = runner(
      (_url, init) =>
        new Promise<Response>((_resolve, reject) => {
          signal = init.signal ?? undefined;
          signal?.addEventListener('abort', () => reject(new DOMException('aborted', 'AbortError')));
        }),
      session(),
    );
    const reply = vi.fn();
    calls.start(request({ id: 9 }), reply);
    await vi.waitFor(() => expect(signal).toBeDefined());
    expect(calls.open(9)).toBe(true);
    calls.cancel(9);
    calls.cancel(404);
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(signal?.aborted).toBe(true);
    expect(calls.open(9)).toBe(false);
    expect(reply).not.toHaveBeenCalled();
  });

  it('close aborts every open call with no reply, and a closed runner starts nothing', async () => {
    const { calls, fetch } = runner(() => new Promise<Response>(() => {}), session());
    const reply = vi.fn();
    calls.start(request({ id: 1 }), reply);
    await vi.waitFor(() => expect(fetch).toHaveBeenCalledTimes(1));
    calls.close();
    calls.start(request({ id: 2 }), reply);
    await new Promise((resolve) => setTimeout(resolve, 10));
    expect(fetch).toHaveBeenCalledTimes(1);
    expect(reply).not.toHaveBeenCalled();
  });
});
