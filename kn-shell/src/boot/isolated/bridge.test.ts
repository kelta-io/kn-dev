// The bridge's host side (kn-dev spec p4/14 C13, C14, C16, Annex B): the handshake, the port given
// once, each frame message's checks and limits, and that no message carries a token.
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import { type BridgeContext, type BridgeDeps, frameMessage, type HostPort, openBridge } from './bridge.ts';
import type { CallReply, CallRunner } from './calls.ts';

interface Vector {
  readonly name: string;
  readonly from?: string;
  readonly def?: string;
  readonly message: unknown;
}

const VECTORS = JSON.parse(
  readFileSync(join(process.cwd(), 'node_modules/@kn/sdk/src/schemas/ui-bridge-vectors.json'), 'utf8'),
) as { readonly valid: readonly Vector[]; readonly invalid: readonly Vector[] };

/** kn-protocol writes an `ArrayBuffer` as `{"$arrayBuffer": "<base64>"}`. */
function revive(value: unknown): unknown {
  if (Array.isArray(value)) {
    return value.map(revive);
  }
  if (typeof value === 'object' && value !== null) {
    const record = value as Record<string, unknown>;
    if (Object.keys(record).length === 1 && typeof record.$arrayBuffer === 'string') {
      return Uint8Array.from(atob(record.$arrayBuffer), (char) => char.charCodeAt(0)).buffer;
    }
    return Object.fromEntries(Object.entries(record).map(([key, item]) => [key, revive(item)]));
  }
  return value;
}

const CONTEXT: BridgeContext = {
  theme: { colorScheme: 'light', tokens: { bg: '#ffffff', fg: '#111111' } },
  locale: 'en',
  direction: 'ltr',
  messages: { 'module.acc-example.title': 'Revenue' },
};

const HELLO = { kn: 'bridge', type: 'hello', protocol: 1 };

function setup(options: { readonly events?: readonly string[]; readonly routes?: readonly string[] } = {}) {
  const frame = document.createElement('iframe');
  document.body.append(frame);
  const contentWindow = frame.contentWindow as Window;
  const connects = vi.spyOn(contentWindow, 'postMessage').mockImplementation(() => undefined);
  const posted: unknown[] = [];
  const port1: HostPort = {
    postMessage: (message) => posted.push(message),
    onmessage: null,
    close: vi.fn(),
  };
  const port2 = { port: 2 } as unknown as Transferable;
  let clock = 0;
  const timers: { run: () => void; ms: number }[] = [];
  const log = vi.fn();
  const deps: BridgeDeps = {
    window,
    document,
    createChannel: vi.fn(() => ({ port1, port2 })),
    now: () => clock,
    setTimeout: (run, ms) => {
      const timer = { run, ms };
      timers.push(timer);
      return timer;
    },
    clearTimeout: (handle) => {
      const index = timers.indexOf(handle as (typeof timers)[number]);
      if (index >= 0) {
        timers.splice(index, 1);
      }
    },
    log,
  };
  const replies: { reply: (answer: CallReply) => void }[] = [];
  const calls: CallRunner = {
    start: vi.fn((_request, reply) => replies.push({ reply })),
    cancel: vi.fn(),
    open: vi.fn(() => false),
    close: vi.fn(),
  };
  const handlers = {
    resize: vi.fn(),
    emit: vi.fn(),
    routeExists: vi.fn((route: string) => (options.routes ?? ['acc-example.report']).includes(route)),
    navigate: vi.fn(),
    ended: vi.fn(),
  };
  let props: Readonly<Record<string, unknown>> = { label: 'Revenue' };
  const bridge = openBridge(
    {
      frame,
      moduleId: 'acc-example',
      key: 'acc-example.chart',
      testId: 'view-node-n1',
      events: options.events ?? ['selected'],
      props: () => props,
      context: () => CONTEXT,
      calls,
      handlers,
    },
    deps,
  );
  const hello = (data: unknown = HELLO, source: unknown = contentWindow, origin = 'null') =>
    window.dispatchEvent(new MessageEvent('message', { data, source: source as Window, origin }));
  const load = () => frame.dispatchEvent(new Event('load'));
  const send = (data: unknown) => port1.onmessage?.({ data } as MessageEvent);
  return {
    frame,
    contentWindow,
    connects,
    posted,
    port1,
    port2,
    deps,
    calls,
    replies,
    handlers,
    bridge,
    log,
    timers,
    hello,
    load,
    send,
    tick: (ms: number) => {
      clock += ms;
    },
    setProps: (next: Readonly<Record<string, unknown>>) => {
      props = next;
    },
  };
}

beforeEach(() => {
  document.body.innerHTML = '';
});
afterEach(() => {
  vi.restoreAllMocks();
});

describe('the handshake (C13)', () => {
  it('a hello from the frame posts connect with one port, once, then init', () => {
    const bridge = setup();
    bridge.hello();
    expect(bridge.connects).toHaveBeenCalledTimes(1);
    expect(bridge.connects).toHaveBeenCalledWith({ kn: 'bridge', type: 'connect', protocol: 1 }, '*', [bridge.port2]);
    expect(bridge.posted[0]).toMatchObject({ type: 'init' });
    bridge.hello();
    bridge.hello();
    expect(bridge.connects).toHaveBeenCalledTimes(1);
    expect(bridge.deps.createChannel).toHaveBeenCalledTimes(1);
  });

  it('ignores a hello from another window, a non-null origin and a malformed hello', () => {
    const bridge = setup();
    const other = document.createElement('iframe');
    document.body.append(other);
    bridge.hello(HELLO, other.contentWindow);
    bridge.hello(HELLO, window);
    bridge.hello(HELLO, bridge.contentWindow, 'https://kelta-modules.example');
    bridge.hello(HELLO, bridge.contentWindow, window.location.origin);
    bridge.hello({ ...HELLO, token: 'x' });
    bridge.hello({ type: 'hello', protocol: 1 });
    bridge.hello('hello');
    expect(bridge.connects).not.toHaveBeenCalled();
    expect(bridge.handlers.ended).not.toHaveBeenCalled();
  });

  it('a hello with another protocol version ends the bridge', () => {
    const bridge = setup();
    bridge.hello({ ...HELLO, protocol: 2 });
    expect(bridge.connects).not.toHaveBeenCalled();
    expect(bridge.handlers.ended).toHaveBeenCalledWith('protocol');
  });

  it('a hello after the second load is ignored, and that load ends the bridge', () => {
    const bridge = setup();
    bridge.load();
    bridge.load();
    expect(bridge.handlers.ended).toHaveBeenCalledWith('timeout');
    bridge.hello();
    expect(bridge.connects).not.toHaveBeenCalled();
  });

  it('the timeout starts at the first load only without a hello', () => {
    const bridge = setup();
    bridge.load();
    expect(bridge.timers.map((timer) => timer.ms)).toEqual([10_000]);
    bridge.timers[0]?.run();
    expect(bridge.handlers.ended).toHaveBeenCalledWith('timeout');

    const early = setup();
    early.hello();
    early.load();
    expect(early.timers).toEqual([]);
    expect(early.handlers.ended).not.toHaveBeenCalled();
  });

  it('no window message is read after connect', () => {
    const bridge = setup();
    bridge.hello();
    bridge.hello({ ...HELLO, protocol: 2 });
    bridge.hello();
    expect(bridge.handlers.ended).not.toHaveBeenCalled();
    expect(bridge.connects).toHaveBeenCalledTimes(1);
  });

  it("a load after the port closes it and ends the bridge, but not the first document's own load", () => {
    const bridge = setup();
    bridge.hello();
    bridge.load();
    expect(bridge.handlers.ended).not.toHaveBeenCalled();
    bridge.load();
    expect(bridge.handlers.ended).toHaveBeenCalledWith('reloaded');
    expect(bridge.port1.close).toHaveBeenCalled();
    expect(bridge.calls.close).toHaveBeenCalled();
  });

  it('a hello after the first load connects, and the next load ends the bridge', () => {
    const bridge = setup();
    bridge.load();
    bridge.hello();
    expect(bridge.connects).toHaveBeenCalledTimes(1);
    expect(bridge.timers).toEqual([]);
    bridge.load();
    expect(bridge.handlers.ended).toHaveBeenCalledWith('reloaded');
    expect(bridge.port1.close).toHaveBeenCalled();
  });

  it('close closes the port and stops every listener', () => {
    const bridge = setup();
    bridge.hello();
    bridge.bridge.close();
    expect(bridge.port1.close).toHaveBeenCalled();
    bridge.load();
    expect(bridge.handlers.ended).not.toHaveBeenCalled();
  });
});

describe('port messages (C13, C14)', () => {
  it("init holds exactly Annex B's members", () => {
    const bridge = setup();
    bridge.hello();
    expect(bridge.posted[0]).toEqual({
      type: 'init',
      key: 'acc-example.chart',
      testId: 'view-node-n1',
      props: { label: 'Revenue' },
      theme: CONTEXT.theme,
      locale: 'en',
      direction: 'ltr',
      messages: CONTEXT.messages,
    });
  });

  it('props and context follow changes once connected, and nothing is sent before', () => {
    const bridge = setup();
    bridge.bridge.props({ label: 'early' });
    expect(bridge.posted).toEqual([]);
    bridge.setProps({ label: 'Costs' });
    bridge.hello();
    expect(bridge.posted[0]).toMatchObject({ type: 'init', props: { label: 'Costs' } });
    bridge.bridge.props({ label: 'Profit' });
    bridge.bridge.context({ ...CONTEXT, direction: 'rtl' });
    expect(bridge.posted.slice(1)).toEqual([
      { type: 'props', props: { label: 'Profit' } },
      { type: 'context', ...CONTEXT, direction: 'rtl' },
    ]);
  });

  it('an invalid message with an id gets BRIDGE_INVALID, one without is dropped; each is counted once', () => {
    const bridge = setup();
    bridge.hello();
    bridge.send({ type: 'fetch', id: 3, url: 'https://example.com/' });
    bridge.send({ type: 'token' });
    bridge.send({ type: 'records', id: 4, collection: 'accounts' });
    bridge.send('not an object');
    expect(bridge.posted.slice(1)).toEqual([
      { type: 'reply', id: 3, ok: false, error: { code: 'BRIDGE_INVALID', detail: expect.any(String) } },
      { type: 'reply', id: 4, ok: false, error: { code: 'BRIDGE_INVALID', detail: expect.any(String) } },
    ]);
    expect(bridge.log).toHaveBeenCalledTimes(1);
    expect(JSON.stringify(bridge.log.mock.calls)).not.toContain('example.com');
  });

  it('every frame vector of ui-bridge.v1 is accepted, every invalid one and every host message refused', () => {
    for (const vector of VECTORS.valid) {
      const accepted = frameMessage(revive(vector.message)) !== null;
      expect([vector.name, accepted]).toEqual([vector.name, vector.from === 'frame' && vector.def !== 'handshake']);
    }
    for (const vector of VECTORS.invalid) {
      expect([vector.name, frameMessage(revive(vector.message))]).toEqual([vector.name, null]);
    }
  });

  it('a message over 262144 bytes, its body excluded, is refused; a body up to 1 MiB passes', () => {
    const big = 'x'.repeat(262_144);
    expect(frameMessage({ type: 'emit', event: 'selected', payload: big })).toBeNull();
    const body = new ArrayBuffer(1_048_576);
    const call = { type: 'call', id: 1, method: 'PUT', path: '/blob', query: [], headers: {}, body };
    expect(frameMessage(call)).not.toBeNull();
    expect(frameMessage({ ...call, body: new ArrayBuffer(1_048_577) })).toBeNull();
    expect(frameMessage({ ...call, body: 'é'.repeat(524_289) })).toBeNull();
  });

  it('resize is clamped to 0–8192 and limited to 30 a second', () => {
    const bridge = setup();
    bridge.hello();
    bridge.send({ type: 'resize', height: 99_999 });
    bridge.send({ type: 'resize', height: -5 });
    expect(bridge.handlers.resize.mock.calls).toEqual([[8192], [0]]);
    for (let index = 0; index < 40; index += 1) {
      bridge.send({ type: 'resize', height: 100 });
    }
    expect(bridge.handlers.resize).toHaveBeenCalledTimes(30);
    bridge.tick(1000);
    bridge.send({ type: 'resize', height: 200 });
    expect(bridge.handlers.resize).toHaveBeenLastCalledWith(200);
  });

  it('emit: an undeclared event is not allowed and dropped, a declared one reaches the handler, 20 a second', () => {
    const bridge = setup();
    bridge.hello();
    bridge.send({ type: 'emit', event: 'deleted', payload: null });
    expect(bridge.handlers.emit).not.toHaveBeenCalled();
    bridge.send({ type: 'emit', event: 'selected', payload: { id: 'r1' } });
    expect(bridge.handlers.emit).toHaveBeenCalledWith('selected', { id: 'r1' });
    for (let index = 0; index < 30; index += 1) {
      bridge.send({ type: 'emit', event: 'selected', payload: index });
    }
    expect(bridge.handlers.emit).toHaveBeenCalledTimes(20);
    expect(bridge.posted.filter((message) => (message as { type: string }).type === 'reply')).toEqual([]);
  });

  it("navigate: another module's or a tenant route, an unknown name, no focus, twice in one focus", () => {
    const bridge = setup({ routes: ['acc-example.report', 'core.app.home'] });
    bridge.hello();
    const navigate = (id: number, route: string) => bridge.send({ type: 'navigate', id, route, params: {} });
    const codes = () =>
      bridge.posted
        .slice(1)
        .map((message) => (message as { ok: boolean; error?: { code: string } }).error?.code ?? 'ok');
    navigate(1, 'other-module.report');
    navigate(2, 'core.app.home');
    navigate(3, 'acc-example.missing');
    navigate(4, 'acc-example.report');
    expect(codes()).toEqual(['BRIDGE_NOT_ALLOWED', 'BRIDGE_NOT_ALLOWED', 'ROUTE_UNKNOWN', 'BRIDGE_NOT_ALLOWED']);
    expect(bridge.handlers.navigate).not.toHaveBeenCalled();
    // The person clicks into the frame: one navigation.
    vi.spyOn(document, 'activeElement', 'get').mockReturnValue(bridge.frame);
    bridge.frame.dispatchEvent(new Event('focus'));
    bridge.send({ type: 'navigate', id: 5, route: 'acc-example.report', params: { id: 'r1' } });
    navigate(6, 'acc-example.report');
    expect(codes().slice(4)).toEqual(['ok', 'BRIDGE_NOT_ALLOWED']);
    expect(bridge.posted[5]).toEqual({ type: 'reply', id: 5, ok: true, result: {} });
    expect(bridge.handlers.navigate).toHaveBeenCalledWith('acc-example.report', { id: 'r1' });
    expect(bridge.handlers.navigate).toHaveBeenCalledTimes(1);
    // A new focus allows one more.
    bridge.frame.dispatchEvent(new Event('blur'));
    bridge.frame.dispatchEvent(new Event('focus'));
    navigate(7, 'acc-example.report');
    expect(bridge.handlers.navigate).toHaveBeenCalledTimes(2);
  });

  it("call is the runner's, its reply on the port; cancel is the runner's, with no reply", () => {
    const bridge = setup();
    bridge.hello();
    bridge.send({ type: 'call', id: 7, method: 'GET', path: '/series', query: [], headers: {} });
    expect(bridge.calls.start).toHaveBeenCalledWith(
      expect.objectContaining({ id: 7, method: 'GET', path: '/series' }),
      expect.any(Function),
    );
    bridge.replies[0]?.reply({ ok: true, result: { status: 200, headers: {}, body: new ArrayBuffer(0) } });
    expect(bridge.posted[1]).toEqual({
      type: 'reply',
      id: 7,
      ok: true,
      result: { status: 200, headers: {}, body: expect.any(ArrayBuffer) },
    });
    bridge.send({ type: 'cancel', id: 8 });
    expect(bridge.calls.cancel).toHaveBeenCalledWith(8);
    expect(bridge.posted).toHaveLength(2);
  });
});

describe('what the bridge never offers (C16)', () => {
  it('no message carries a token', () => {
    const tokens = ['eyJhbGciOiJSUzI1NiJ9.access-token-value.sig', 'id-token-value', 'refresh-token-value'];
    localStorage.setItem('kelta_auth_tokens:acme', JSON.stringify({ access: tokens[0], id: tokens[1] }));
    const bridge = setup();
    bridge.hello();
    bridge.bridge.props({ label: 'x' });
    bridge.bridge.context(CONTEXT);
    bridge.send({ type: 'navigate', id: 1, route: 'acc-example.report', params: {} });
    bridge.send({ type: 'bogus', id: 2 });
    bridge.send({ type: 'call', id: 3, method: 'GET', path: '/series', query: [], headers: {} });
    bridge.replies[0]?.reply({ ok: false, error: { code: 'SESSION_ENDED', detail: 'x' } });
    const sent = JSON.stringify([...bridge.posted, ...bridge.connects.mock.calls.map((call) => call[0])]);
    expect(bridge.posted.length).toBeGreaterThan(3);
    for (const token of tokens) {
      expect(sent).not.toContain(token);
    }
    expect(sent).not.toMatch(/authorization|cookie|bearer/i);
    localStorage.clear();
  });
});
