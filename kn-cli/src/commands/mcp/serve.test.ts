import { describe, expect, it } from 'vitest';
import { FakePlatform, type FakeRuntime, fakeRuntime, json, pushableStdin, SLUG } from '../../testing/fakes.ts';
import { browserLogin, cli, until } from '../../testing/seed.ts';
import { eventMessages, lines, MAX_LINE_BYTES, mcpHeaders } from './serve.ts';

// biome-ignore lint/suspicious/noExplicitAny: parsed JSON in a test, read by member
type Message = Record<string, any>;
type Answer = (message: Message, request: Request) => Response | Promise<Response>;

const sse = (message: unknown, extra = ''): Response =>
  new Response(`${extra}event: message\ndata: ${JSON.stringify(message)}\n\n`, {
    headers: { 'Content-Type': 'text/event-stream' },
  });
const result = (message: Message, value: unknown = {}): Response =>
  sse({ jsonrpc: '2.0', id: message.id, result: value });
const INIT = { jsonrpc: '2.0', id: 0, method: 'initialize', params: { protocolVersion: '2025-11-25' } };

interface Serving {
  rt: FakeRuntime;
  platform: FakePlatform;
  stdin: ReturnType<typeof pushableStdin>;
  sent: Message[];
  exit: Promise<number>;
  send(message: unknown): void;
  out(): Message[];
  answers(count: number): Promise<Message[]>;
}

async function serve(answer: Answer, argv: string[] = [], env: Record<string, string> = {}): Promise<Serving> {
  const platform = new FakePlatform();
  const sent: Message[] = [];
  let current = answer;
  platform.extra = async (request) => {
    const address = argv.includes('--admin') ? '/admin' : '';
    if (new URL(request.url).pathname !== `/${SLUG}/modules/kn-mcp${address}`) {
      return new Response(null, { status: 599 });
    }
    if (!platform.authorized(request)) return json({ errors: [{ status: '401', code: 'UNAUTHENTICATED' }] }, 401);
    const message = JSON.parse(await request.text()) as Message;
    sent.push(message);
    return current(message, request);
  };
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file', ...env } });
  if ((await browserLogin(rt)) !== 0) throw new Error('sign-in failed');
  rt.captured.out = '';
  rt.captured.err = '';
  rt.requests.length = 0;
  const stdin = pushableStdin();
  rt.stdinStream = stdin.stream;
  const exit = cli(rt, ['mcp', 'serve', ...argv]);
  const out = (): Message[] =>
    rt.captured.out
      .split('\n')
      // Other commands in the same test print to the same stdout; the proxy's lines are JSON-RPC.
      .filter((l) => l.startsWith('{"jsonrpc"'))
      .map((l) => JSON.parse(l) as Message);
  const serving: Serving = {
    rt,
    platform,
    stdin,
    sent,
    exit,
    send: (message) => stdin.write(`${typeof message === 'string' ? message : JSON.stringify(message)}\n`),
    out,
    answers: (count) => until(() => (out().length >= count ? out() : null)),
  };
  Object.defineProperty(serving, 'answer', { set: (a: Answer) => (current = a) });
  return serving;
}

function deferred(): { promise: Promise<void>; resolve: () => void } {
  let resolve: () => void = () => {};
  const promise = new Promise<void>((r) => {
    resolve = r;
  });
  return { promise, resolve };
}

const kn = (rt: FakeRuntime) => rt.requests.filter((r) => r.url.endsWith('/modules/kn-mcp'));

describe('kelta mcp serve: answers (kn-dev spec p5/22 C6, C8)', () => {
  it('forwards each line and writes each answer on one line', async () => {
    const s = await serve((m) => result(m, { echo: m.method }));
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 'a', method: 'tools/list' });
    s.send({ jsonrpc: '2.0', id: 2, method: 'tools/call', params: { name: 'x' } });
    s.stdin.end();
    expect(await s.exit).toBe(0);
    expect(
      s
        .out()
        .map((m) => m.result.echo)
        .sort(),
    ).toEqual(['initialize', 'tools/call', 'tools/list']);
    expect(s.rt.captured.out.split('\n').filter(Boolean)).toHaveLength(3);
    expect(s.rt.captured.err).toBe(`kelta mcp serve: https://kelta.example/${SLUG} as ${SLUG}\n`);
  });

  // kn-dev spec p8/41 R29.
  it('--admin sends every message to the admin address', async () => {
    const s = await serve((m) => (m.id === 1 ? json({}, 404) : result(m)), ['--admin']);
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/list' });
    s.send({ jsonrpc: '2.0', id: 2, method: 'tools/list', params: { address: 'user' } });
    s.stdin.end();
    expect(await s.exit).toBe(0);
    expect(s.rt.requests.map((r) => r.url)).toEqual(
      Array(3).fill(`https://kelta.example/${SLUG}/modules/kn-mcp/admin`),
    );
    const refused = s.out().find((m) => m.id === 1);
    expect(refused?.error.message).toContain('MCP_NOT_INSTALLED');
    expect(refused?.error.message).toContain('admin address');
    expect(s.rt.captured.err).toBe(`kelta mcp serve: https://kelta.example/${SLUG} (admin) as ${SLUG}\n`);
  });

  it('ids and bodies unchanged', async () => {
    const s = await serve((m) => result(m));
    const body = {
      jsonrpc: '2.0',
      id: 'x-1',
      method: 'tools/call',
      params: { name: 'n', arguments: { a: [1, { b: 'ü' }] } },
    };
    s.send(body);
    s.stdin.end();
    await s.exit;
    expect(kn(s.rt)[0]?.body).toBe(JSON.stringify(body));
    expect(s.out()[0]?.id).toBe('x-1');
  });

  it('202 writes nothing', async () => {
    const s = await serve((m) =>
      m.id === undefined || m.method === undefined ? new Response(null, { status: 202 }) : result(m),
    );
    s.send(INIT);
    s.send({ jsonrpc: '2.0', method: 'notifications/initialized' });
    s.send({ jsonrpc: '2.0', id: 9, result: {} });
    s.stdin.end();
    await s.exit;
    expect(s.sent).toHaveLength(3);
    expect(s.out()).toHaveLength(1);
  });

  it('json and event-stream answers', async () => {
    const s = await serve((m) =>
      m.id === 1 ? json({ jsonrpc: '2.0', id: 1, result: { via: 'json' } }) : result(m, { via: 'sse' }),
    );
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/list' });
    s.stdin.end();
    await s.exit;
    expect(s.out().map((m) => m.result.via)).toEqual(['sse', 'json']);
  });

  it('keep-alive comments ignored', async () => {
    expect(eventMessages(': keep-alive\n\n: keep-alive\n\nevent: message\ndata: {"a":1}\n\n')).toEqual(['{"a":1}']);
    expect(eventMessages('event: other\ndata: x\n\ndata: {"b":\ndata: 2}\r\n\r\n')).toEqual(['{"b":\n2}']);
    const s = await serve((m) => sse({ jsonrpc: '2.0', id: m.id, result: {} }, ': keep-alive\n\n'));
    s.send(INIT);
    s.stdin.end();
    await s.exit;
    expect(s.out()).toEqual([{ jsonrpc: '2.0', id: 0, result: {} }]);
  });

  it('status to JSON-RPC error', async () => {
    const s = await serve((m) =>
      m.id === 1
        ? json({ errors: [{ status: '403', code: 'FORBIDDEN', detail: 'no KN_MCP__USE' }] }, 403)
        : m.id === 2
          ? new Response('gone', { status: 404 })
          : result(m),
    );
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/list' });
    s.send({ jsonrpc: '2.0', id: 2, method: 'tools/list' });
    s.stdin.end();
    await s.exit;
    const [, forbidden, missing] = s.out().sort((a, b) => a.id - b.id);
    expect(forbidden?.error).toMatchObject({
      code: -32000,
      message: 'FORBIDDEN: no KN_MCP__USE',
      data: { status: 403 },
    });
    expect(missing?.error).toMatchObject({ code: -32000, data: { status: 404 } });
    expect(missing?.error.message).toMatch(/^MCP_NOT_INSTALLED: /);
  });

  it("kn-mcp's JSON-RPC 400 passes through", async () => {
    const error = { code: -32602, message: 'Invalid params' };
    const s = await serve((m) => (m.id === 1 ? json({ jsonrpc: '2.0', id: null, error }, 400) : result(m)));
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/call' });
    s.stdin.end();
    await s.exit;
    expect(s.out()[1]).toEqual({ jsonrpc: '2.0', id: 1, error });
  });

  it('-32700 for bad JSON, -32600 for a non-object and an oversize line (bounded buffer)', async () => {
    const s = await serve((m) => result(m));
    s.send(INIT);
    s.send('{not json');
    s.send('[1,2]');
    s.send('"x"');
    s.stdin.write(`{"a":"${'x'.repeat(MAX_LINE_BYTES)}"}\n`);
    s.send({ jsonrpc: '2.0', id: 5, method: 'ping' });
    s.stdin.end();
    expect(await s.exit).toBe(0);
    const out = s.out();
    expect(out.filter((m) => m.error?.code === -32700)).toEqual([
      { jsonrpc: '2.0', id: null, error: { code: -32700, message: 'Parse error' } },
    ]);
    expect(out.filter((m) => m.error?.code === -32600).map((m) => m.id)).toEqual([null, null, null]);
    expect(out.find((m) => m.id === 5)?.result).toEqual({});
    expect(s.sent.map((m) => m.id)).toEqual([0, 5]);
  });

  it('the line splitter never holds more than the limit', async () => {
    async function* chunks() {
      yield new TextEncoder().encode('abc');
      yield new TextEncoder().encode('defghij\nok\r\n');
      yield new TextEncoder().encode('tail');
    }
    const seen = [];
    for await (const item of lines(chunks(), 5)) seen.push(item);
    expect(seen).toEqual([{ kind: 'overflow' }, { kind: 'line', text: 'ok' }, { kind: 'line', text: 'tail' }]);
  });

  it("a null-id JSON-RPC error gets the request's id", async () => {
    const s = await serve((m) =>
      m.id === 7 ? sse({ jsonrpc: '2.0', id: null, error: { code: -32603, message: 'x' } }) : result(m),
    );
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 7, method: 'tools/call' });
    s.stdin.end();
    await s.exit;
    expect(s.out()[1]?.id).toBe(7);
  });

  it('stdout holds only JSON-RPC lines', async () => {
    const s = await serve((m) => (m.id === undefined ? new Response(null, { status: 202 }) : result(m)), ['--verbose']);
    s.send(INIT);
    s.send('bad');
    s.send({ jsonrpc: '2.0', method: 'notifications/x' });
    s.stdin.end();
    await s.exit;
    const printed = s.rt.captured.out.split('\n').filter(Boolean);
    expect(printed).toHaveLength(2);
    for (const line of printed) expect(JSON.parse(line).jsonrpc).toBe('2.0');
    expect(s.rt.captured.err).toContain('POST');
  });

  it('EOF waits for in-flight then exits 0', async () => {
    const gate = deferred();
    const s = await serve(async (m) => {
      if (m.id === 1) await gate.promise;
      return result(m);
    });
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/call' });
    s.stdin.end();
    await s.answers(1);
    let done = false;
    void s.exit.then(() => (done = true));
    await new Promise((r) => setTimeout(r, 30));
    expect(done).toBe(false);
    gate.resolve();
    expect(await s.exit).toBe(0);
    expect(s.out()).toHaveLength(2);
  });

  it('SIGTERM exits 0', async () => {
    const s = await serve(() => new Promise<Response>(() => {}));
    s.send(INIT);
    await until(() => (s.sent.length > 0 ? true : null));
    s.rt.interrupt();
    expect(await s.exit).toBe(0);
    expect(s.out()).toEqual([]);
    expect(s.rt.interrupts).toEqual([]);
  });

  it('with no session exits 3 before reading stdin', async () => {
    const rt = fakeRuntime();
    let read = false;
    rt.stdinStream = {
      [Symbol.asyncIterator]() {
        read = true;
        return { next: async () => ({ done: true, value: undefined }) };
      },
    };
    expect(await cli(rt, ['mcp', 'serve'])).toBe(3);
    expect(read).toBe(false);
  });
});

describe('kelta mcp serve: order and deadlines (kn-dev spec p5/22 C9)', () => {
  it('the first message is alone', async () => {
    const gate = deferred();
    const s = await serve(async (m) => {
      if (m.id === 0) await gate.promise;
      return result(m);
    });
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/list' });
    s.send({ jsonrpc: '2.0', method: 'notifications/initialized' });
    await new Promise((r) => setTimeout(r, 30));
    expect(s.sent.map((m) => m.id)).toEqual([0]);
    gate.resolve();
    s.stdin.end();
    await s.exit;
    expect(s.sent[0]?.id).toBe(0);
    expect(s.sent).toHaveLength(3);
  });

  it('MCP-Protocol-Version after initialize', async () => {
    const s = await serve((m) =>
      m.method === 'initialize' ? result(m, { protocolVersion: '2025-06-18' }) : result(m),
    );
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/list' });
    s.stdin.end();
    await s.exit;
    const [first, second] = kn(s.rt);
    expect(first?.headers['mcp-protocol-version']).toBeUndefined();
    expect(second?.headers['mcp-protocol-version']).toBe('2025-06-18');
  });

  it('at most --max-in-flight', async () => {
    let active = 0;
    let peak = 0;
    const s = await serve(
      async (m) => {
        if (m.id === 0) return result(m);
        active += 1;
        peak = Math.max(peak, active);
        await new Promise((r) => setTimeout(r, 15));
        active -= 1;
        return result(m);
      },
      ['--max-in-flight', '2'],
    );
    s.send(INIT);
    for (let i = 1; i <= 6; i += 1) s.send({ jsonrpc: '2.0', id: i, method: 'tools/call' });
    s.stdin.end();
    await s.exit;
    expect(peak).toBe(2);
    expect(s.sent.slice(1).map((m) => m.id)).toEqual([1, 2, 3, 4, 5, 6]);
    expect(s.out()).toHaveLength(7);
    for (const flag of [
      ['--max-in-flight', '0'],
      ['--max-in-flight', '33'],
      ['--timeout', '9'],
      ['--timeout', '601'],
    ]) {
      expect(await cli(s.rt, ['mcp', 'serve', ...flag])).toBe(2);
    }
  });

  it('answers never interleave', async () => {
    const big = 'y'.repeat(200_000);
    const s = await serve(async (m) => {
      await new Promise((r) => setTimeout(r, Math.random() * 10));
      return result(m, { big });
    });
    s.send(INIT);
    for (let i = 1; i <= 8; i += 1) s.send({ jsonrpc: '2.0', id: i, method: 'tools/call' });
    s.stdin.end();
    await s.exit;
    expect(
      s
        .out()
        .map((m) => m.id)
        .sort((a, b) => a - b),
    ).toEqual([0, 1, 2, 3, 4, 5, 6, 7, 8]);
    for (const m of s.out()) expect(m.result.big).toBe(big);
  });

  it('deadline answers MCP_TIMEOUT', async () => {
    const s = await serve((m) => (m.id === 1 ? new Promise<Response>(() => {}) : result(m)), ['--timeout', '10']);
    s.send(INIT);
    await s.answers(1);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/call' });
    await until(() => (s.sent.length === 2 ? true : null));
    s.rt.setNow(Date.now() + 11_000);
    // The deadline is the transport's timer (fetch.ts); a real 10 s wait is avoided by aborting it.
    const answer = await until(() => s.out().find((m) => m.id === 1) ?? null, 15_000);
    expect(answer.error.message).toMatch(/^MCP_TIMEOUT: /);
    expect(answer.error.data).toMatchObject({ status: null });
    s.stdin.end();
    await s.exit;
  }, 20_000);

  it('notifications and ping bypass the cap', async () => {
    const gate = deferred();
    const s = await serve(
      async (m) => {
        if (m.method === 'tools/call') await gate.promise;
        return m.id === undefined ? new Response(null, { status: 202 }) : result(m);
      },
      ['--max-in-flight', '1'],
    );
    s.send(INIT);
    await s.answers(1);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/call' });
    s.send({ jsonrpc: '2.0', id: 2, method: 'tools/call' });
    s.send({ jsonrpc: '2.0', id: 3, method: 'ping' });
    s.send({ jsonrpc: '2.0', method: 'notifications/progress' });
    await until(() => (s.out().some((m) => m.id === 3) ? true : null));
    expect(s.sent.map((m) => m.id ?? m.method)).toEqual([0, 1, 3, 'notifications/progress']);
    gate.resolve();
    s.stdin.end();
    await s.exit;
    expect(s.sent).toHaveLength(5);
  });

  it('a cancel aborts locally and writes no answer', async () => {
    const s = await serve(
      (m) =>
        m.method === 'tools/call'
          ? new Promise<Response>(() => {})
          : m.id === undefined
            ? new Response(null, { status: 202 })
            : result(m),
      ['--max-in-flight', '1'],
    );
    s.send(INIT);
    await s.answers(1);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/call' });
    s.send({ jsonrpc: '2.0', id: 2, method: 'tools/call' });
    await until(() => (s.sent.length === 2 ? true : null));
    // 2 waits behind the cap: its cancel drops it unsent; 1's cancel aborts the request.
    s.send({ jsonrpc: '2.0', method: 'notifications/cancelled', params: { requestId: 2 } });
    s.send({ jsonrpc: '2.0', method: 'notifications/cancelled', params: { requestId: 1 } });
    s.stdin.end();
    expect(await s.exit).toBe(0);
    expect(s.out()).toHaveLength(1);
    expect(s.sent.filter((m) => m.method === 'tools/call').map((m) => m.id)).toEqual([1]);
    expect(s.sent.filter((m) => m.method === 'notifications/cancelled')).toHaveLength(2);
  });
});

describe('kelta mcp serve: the session (kn-dev spec p5/22 C10)', () => {
  it('a refresh under the lock while another command refreshes', async () => {
    const s = await serve((m) => result(m));
    s.platform.expiresIn = 0;
    // Expire the stored access token: both the proxy and `auth status` refresh it.
    s.rt.setNow(Date.now() + 3_600_000);
    s.send(INIT);
    const status = cli(s.rt, ['auth', 'status', '--output', 'json']);
    await s.answers(1);
    expect(await status).toBe(0);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/list' });
    await s.answers(2);
    s.stdin.end();
    await s.exit;
    expect([...s.platform.families.values()].every((f) => f.live)).toBe(true);
    expect(s.out().every((m) => m.result !== undefined)).toBe(true);
  });

  it('SESSION_ENDED, then AUTH_REQUIRED, then a new sign-in is used without a restart', async () => {
    const s = await serve((m) => result(m));
    s.send(INIT);
    await s.answers(1);
    for (const family of s.platform.families.values()) family.live = false;
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/list' });
    await s.answers(2);
    s.send({ jsonrpc: '2.0', id: 2, method: 'tools/list' });
    await s.answers(3);
    const [, ended, required] = s.out();
    expect(ended?.error.message).toMatch(/^SESSION_ENDED: /);
    expect(required?.error.message).toMatch(/^AUTH_REQUIRED: /);
    expect(ended?.error.data.status).toBeNull();
    // A sign-in in another terminal: the next request uses it.
    const stdinStream = s.rt.stdinStream;
    expect(await browserLogin(s.rt)).toBe(0);
    s.rt.stdinStream = stdinStream;
    s.send({ jsonrpc: '2.0', id: 3, method: 'tools/list' });
    const answers = await until(() => s.out().find((m) => m.id === 3) ?? null);
    expect(answers.result).toEqual({});
    s.stdin.end();
    expect(await s.exit).toBe(0);
  });
});

const V26 = '2026-07-28';
const META = { 'io.modelcontextprotocol/protocolVersion': V26, 'io.modelcontextprotocol/clientCapabilities': {} };
const modern = (id: number, method: string, params: Message = {}): Message => ({
  jsonrpc: '2.0',
  id,
  method,
  params: { ...params, _meta: META },
});

describe('kelta mcp serve: MCP 2026-07-28 (kn-dev spec p5/22 C7, p8/12 C1, C3)', () => {
  it('a 2026 request without initialize carries its version, Mcp-Method and Mcp-Name', async () => {
    const s = await serve((m) => result(m));
    s.send(modern(1, 'server/discover'));
    s.send(modern(2, 'tools/call', { name: 'list_records', arguments: {} }));
    s.send(modern(3, 'resources/read', { uri: 'kn://collections/accounts' }));
    s.send(modern(4, 'tools/list'));
    s.stdin.end();
    expect(await s.exit).toBe(0);
    const byId = new Map(kn(s.rt).map((r) => [JSON.parse(r.body as string).id as number, r.headers]));
    for (const id of [1, 2, 3, 4]) expect(byId.get(id)?.['mcp-protocol-version']).toBe(V26);
    expect(byId.get(1)?.['mcp-method']).toBe('server/discover');
    expect(byId.get(1)?.['mcp-name']).toBeUndefined();
    expect(byId.get(2)?.['mcp-method']).toBe('tools/call');
    expect(byId.get(2)?.['mcp-name']).toBe('list_records');
    expect(byId.get(3)?.['mcp-name']).toBe('kn://collections/accounts');
    expect(byId.get(4)?.['mcp-name']).toBeUndefined();
    expect(s.out()).toHaveLength(4);
  });

  it('a 2025 session is unchanged: no routing headers, the negotiated version', async () => {
    const s = await serve((m) =>
      m.method === 'initialize' ? result(m, { protocolVersion: '2025-11-25' }) : result(m),
    );
    s.send(INIT);
    s.send({ jsonrpc: '2.0', id: 1, method: 'tools/call', params: { name: 'x' } });
    s.stdin.end();
    await s.exit;
    const [first, second] = kn(s.rt);
    expect(Object.keys(first?.headers ?? {}).sort()).toEqual(['accept', 'authorization', 'content-type']);
    expect(Object.keys(second?.headers ?? {}).sort()).toEqual([
      'accept',
      'authorization',
      'content-type',
      'mcp-protocol-version',
    ]);
    expect(second?.headers['mcp-protocol-version']).toBe('2025-11-25');
  });

  it("a message's own _meta version wins over the negotiated one", async () => {
    const s = await serve((m) =>
      m.method === 'initialize' ? result(m, { protocolVersion: '2025-11-25' }) : result(m),
    );
    s.send(INIT);
    s.send(modern(1, 'tools/list'));
    s.stdin.end();
    await s.exit;
    expect(kn(s.rt)[1]?.headers['mcp-protocol-version']).toBe(V26);
  });

  it('a JSON -32022 reaches the client as the JSON-RPC error, with its id', async () => {
    const error = {
      code: -32022,
      message: 'Unsupported protocol version',
      data: { supported: ['2025-11-25', '2025-06-18', '2025-03-26'], requested: V26 },
    };
    const s = await serve(() => json({ jsonrpc: '2.0', id: null, error }, 400));
    s.send(modern(7, 'server/discover'));
    s.stdin.end();
    await s.exit;
    expect(s.out()).toEqual([{ jsonrpc: '2.0', id: 7, error }]);
  });
});

describe('mcpHeaders (kn-dev spec p5/22 C7)', () => {
  const call = (name: unknown, meta: unknown = META): Message => ({
    jsonrpc: '2.0',
    id: 1,
    method: 'tools/call',
    params: { name, _meta: meta },
  });

  it('plain ASCII names go as they are', () => {
    expect(mcpHeaders(call('get_record'), undefined)).toEqual({
      protocolVersion: V26,
      method: 'tools/call',
      name: 'get_record',
    });
  });

  it('a name that is not plain ASCII, or looks like the sentinel, is base64 (standard, padded)', () => {
    expect(mcpHeaders(call('Hello, 世界'), undefined).name).toBe('=?base64?SGVsbG8sIOS4lueVjA==?=');
    expect(mcpHeaders(call('=?base64?eA==?='), undefined).name).toBe(
      `=?base64?${Buffer.from('=?base64?eA==?=').toString('base64')}?=`,
    );
    expect(mcpHeaders(call(' padded'), undefined).name).toBe(`=?base64?${Buffer.from(' padded').toString('base64')}?=`);
    expect(mcpHeaders(call('a\nb'), undefined).name).toBe(`=?base64?${Buffer.from('a\nb').toString('base64')}?=`);
    expect(mcpHeaders(call(''), undefined).name).toBe('=?base64??=');
    // Not the sentinel (kn-mcp compares the exact prefix): sent as is.
    expect(mcpHeaders(call('=?BASE64?eA==?='), undefined).name).toBe('=?BASE64?eA==?=');
  });

  it('a non-string name is left out, so kn-mcp refuses it', () => {
    expect(mcpHeaders(call(3), undefined)).toEqual({ protocolVersion: V26, method: 'tools/call' });
  });

  it('a version that cannot be a header is left out; no _meta string means the 2025 shape', () => {
    expect(mcpHeaders(call('x', { 'io.modelcontextprotocol/protocolVersion': 'bad\nvalue' }), '2025-06-18')).toEqual({
      method: 'tools/call',
      name: 'x',
    });
    expect(mcpHeaders(call('x', { 'io.modelcontextprotocol/protocolVersion': 20260728 }), '2025-06-18')).toEqual({
      protocolVersion: '2025-06-18',
    });
    expect(mcpHeaders(call('x', null), undefined)).toEqual({});
  });

  it('a method that cannot be a header is left out', () => {
    const message = { jsonrpc: '2.0', id: 1, method: 'tools/llamar ñ', params: { _meta: META } };
    expect(mcpHeaders(message, undefined)).toEqual({ protocolVersion: V26 });
  });
});
