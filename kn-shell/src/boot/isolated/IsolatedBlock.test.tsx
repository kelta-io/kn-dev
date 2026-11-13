// The frame element of an isolated module block (kn-dev spec p4/14 C12, C14, C18): its attributes
// exactly, the handshake in either order, teardown on a later load, Retry as a new element, the ref
// leaving, the 32-frame cap, and the attribution line.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { act, screen } from '@testing-library/react';
import { type ComponentType, type ReactNode, useState } from 'react';
import { afterEach, beforeEach, describe, expect, it, vi } from 'vitest';
import type { ModuleHost } from '../../shell/context.tsx';
import { ORIGIN, SLUG } from '../../testing/fakes.ts';
import { renderWithShell } from '../../testing/shell.tsx';
import type { ModuleLoader } from '../bundles.ts';
import type { BridgeDeps, HostPort } from './bridge.ts';
import { isolatedBlock } from './IsolatedBlock.tsx';
import { createIsolatedRefs } from './refs.ts';

const HEX = 'b'.repeat(64);
const FRAMES = `https://kelta-modules.example/${SLUG}/module-ui/acc-example/${HEX}/frames/`;
const KEY = 'acc-example.chart';
const HELLO = { kn: 'bridge', type: 'hello', protocol: 1 };

const resource = (over: Record<string, unknown> = {}) => ({
  type: 'ui-isolated-modules',
  id: '0193f5b0-1c2d-7e3f-8a4b-5c6d7e8f9a0c',
  attributes: {
    moduleId: 'acc-example',
    version: '1.0.0',
    name: 'Example',
    frames: FRAMES,
    exposes: {
      [KEY]: {
        kind: 'block',
        contract: { version: '1.0.0', props: { type: 'object' }, slots: [], events: ['selected'] },
      },
    },
    ...over,
  },
});

const NO_LOADER: ModuleLoader = {
  setRefs: () => undefined,
  refs: () => [],
  refFor: () => undefined,
  loadModule: () => Promise.reject(new Error('none')),
  subscribe: () => () => undefined,
};

function harness() {
  const refs = createIsolatedRefs({
    origin: ORIGIN,
    issuerOrigin: 'https://auth.example',
    slug: SLUG,
    firstParty: new Set(),
  });
  refs.setRefs([resource()], []);
  const ports: (HostPort & { readonly posted: unknown[] })[] = [];
  const timers: { run: () => void; ms: number }[] = [];
  const deps: BridgeDeps = {
    window,
    document,
    createChannel: () => {
      const posted: unknown[] = [];
      const port = { posted, postMessage: (message: unknown) => posted.push(message), onmessage: null, close: vi.fn() };
      ports.push(port);
      return { port1: port, port2: {} as Transferable };
    },
    now: () => 0,
    setTimeout: (run, ms) => {
      const timer = { run, ms };
      timers.push(timer);
      return timer;
    },
    clearTimeout: () => undefined,
    log: () => undefined,
  };
  const host: ModuleHost = {
    loader: NO_LOADER,
    recheck: vi.fn(async () => undefined),
    reload: vi.fn(),
    isolated: refs,
    bridgeDeps: deps,
  };
  const ref = refs.refFor(KEY);
  if (ref === undefined) {
    throw new Error('the ref was refused');
  }
  const Block = isolatedBlock(host, refs, ref, KEY);
  return { refs, ports, timers, host, Block };
}

const nodeProps = (id: string, over: Partial<ViewComponentProps> = {}) =>
  ({
    testId: `view-node-${id}`,
    nodeId: id,
    storageKey: `t:v:${id}`,
    props: { label: 'Revenue' },
    slots: {},
    on: {},
    pending: false,
    form: {} as ViewComponentProps['form'],
    ...over,
  }) as ViewComponentProps;

function frameOf(id = 'n1'): HTMLIFrameElement {
  return screen.getByTestId(`view-node-${id}-module-frame`) as HTMLIFrameElement;
}

function hello(frame: HTMLIFrameElement, data: unknown = HELLO) {
  act(() => {
    window.dispatchEvent(new MessageEvent('message', { data, source: frame.contentWindow, origin: 'null' }));
  });
}

function load(frame: HTMLIFrameElement) {
  act(() => {
    frame.dispatchEvent(new Event('load'));
  });
}

function render(Block: ComponentType<ViewComponentProps>, id = 'n1', over: Partial<ViewComponentProps> = {}) {
  return renderWithShell(<Block {...nodeProps(id, over)} />);
}

/** Spies on the frame window's `postMessage`, where `connect` goes. */
const connects = (frame: HTMLIFrameElement) =>
  vi.spyOn(frame.contentWindow as Window, 'postMessage').mockImplementation(() => undefined);

beforeEach(() => {
  document.body.innerHTML = '';
});
afterEach(() => vi.restoreAllMocks());

let setLabel: (label: string) => void = () => undefined;

/** One node whose `label` prop a test changes. */
function Holder({
  Block,
  on,
}: {
  readonly Block: ComponentType<ViewComponentProps>;
  readonly on: ViewComponentProps['on'];
}): ReactNode {
  const [label, set] = useState('Revenue');
  setLabel = set;
  return <Block {...nodeProps('n1', { on, props: { label } })} />;
}

describe('IsolatedBlock', () => {
  it('renders the frame with exactly its attributes', () => {
    const { Block } = harness();
    render(Block);
    const frame = frameOf();
    expect(frame.getAttributeNames().sort()).toEqual([
      'class',
      'data-testid',
      'referrerpolicy',
      'sandbox',
      'src',
      'style',
      'title',
    ]);
    expect(frame.getAttribute('sandbox')).toBe('allow-scripts');
    expect(frame.getAttribute('referrerpolicy')).toBe('no-referrer');
    expect(frame.getAttribute('src')).toBe(`${FRAMES}${encodeURIComponent(KEY)}.html`);
    expect(frame.getAttribute('src')).not.toMatch(/[?#]/);
    expect(frame.getAttribute('title')).toBe(KEY);
    expect(frame.style.height).toBe('150px');
    for (const name of ['allow', 'srcdoc', 'name', 'csp', 'loading']) {
      expect(frame.hasAttribute(name)).toBe(false);
    }
  });

  it('attribution names the module and its id above the frame, sticky', () => {
    const { Block } = harness();
    render(Block);
    const line = screen.getByTestId('view-node-n1-module-source');
    expect(line).toHaveTextContent('Third-party module · Example (acc-example)');
    expect(line.className).toContain('sticky');
    expect(line.className).toContain('top-0');
    expect(line.querySelector('button, a, input')).toBeNull();
    const frame = frameOf();
    expect(line.compareDocumentPosition(frame) & Node.DOCUMENT_POSITION_FOLLOWING).toBeTruthy();
    expect(frame.contains(line)).toBe(false);
    expect(line.parentElement).toBe(frame.parentElement);
  });

  it('a hello before the first load connects, and that load keeps the bridge', () => {
    const { Block, ports } = harness();
    render(Block);
    const frame = frameOf();
    const connect = connects(frame);
    hello(frame);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(ports[0]?.posted[0]).toMatchObject({ type: 'init', key: KEY, testId: 'view-node-n1' });
    load(frame);
    expect(screen.getByTestId('view-node-n1-module-frame')).toBe(frame);
  });

  it('a hello after the first load connects too', () => {
    const { Block, timers } = harness();
    render(Block);
    const frame = frameOf();
    const connect = connects(frame);
    load(frame);
    expect(timers.map((timer) => timer.ms)).toEqual([10_000]);
    hello(frame);
    expect(connect).toHaveBeenCalledTimes(1);
    expect(frameOf()).toBe(frame);
  });

  it('a load after the port tears down and shows Retry; Retry makes a new element', async () => {
    const { Block, ports } = harness();
    const { user } = render(Block);
    const frame = frameOf();
    connects(frame);
    hello(frame);
    load(frame);
    load(frame);
    expect(ports[0]?.close).toHaveBeenCalled();
    expect(screen.queryByTestId('view-node-n1-module-frame')).toBeNull();
    expect(screen.getByTestId('view-node-n1-module-unavailable')).toBeInTheDocument();
    await user.click(screen.getByTestId('view-node-n1-module-retry'));
    const fresh = frameOf();
    expect(fresh).not.toBe(frame);
    expect(fresh.isConnected).toBe(true);
    expect(frame.isConnected).toBe(false);
  });

  it.each([
    [
      'no hello by the timeout',
      (frame: HTMLIFrameElement, timers: { run: () => void }[]) => {
        load(frame);
        act(() => timers[0]?.run());
      },
    ],
    [
      'a second load with no hello',
      (frame: HTMLIFrameElement) => {
        load(frame);
        load(frame);
      },
    ],
    ['a hello with another protocol version', (frame: HTMLIFrameElement) => hello(frame, { ...HELLO, protocol: 2 })],
  ])('%s tears down and shows Retry', (_name, act_) => {
    const { Block, timers } = harness();
    render(Block);
    act_(frameOf(), timers);
    expect(screen.queryByTestId('view-node-n1-module-frame')).toBeNull();
    expect(screen.getByTestId('view-node-n1-module-retry')).toBeInTheDocument();
  });

  it('unmount closes the port', () => {
    const { Block, ports } = harness();
    const { unmount } = render(Block);
    const frame = frameOf();
    connects(frame);
    hello(frame);
    unmount();
    expect(ports[0]?.close).toHaveBeenCalled();
  });

  it('a re-read without the ref closes the port and shows unavailable without Retry; with it, a new frame', () => {
    const { Block, ports, refs } = harness();
    render(Block);
    const frame = frameOf();
    connects(frame);
    hello(frame);
    act(() => refs.setRefs([], []));
    expect(ports[0]?.close).toHaveBeenCalled();
    expect(screen.queryByTestId('view-node-n1-module-frame')).toBeNull();
    expect(screen.getByTestId('view-node-n1-module-unavailable')).toBeInTheDocument();
    expect(screen.queryByTestId('view-node-n1-module-retry')).toBeNull();
    act(() => refs.setRefs([resource()], []));
    expect(frameOf()).not.toBe(frame);
  });

  it("props follow changes; a declared emit reaches the node's on handler with its payload", () => {
    const { Block, ports } = harness();
    const selected = vi.fn();
    renderWithShell(<Holder Block={Block} on={{ selected }} />);
    const frame = frameOf();
    connects(frame);
    hello(frame);
    act(() => setLabel('Costs'));
    expect(ports[0]?.posted.at(-1)).toEqual({ type: 'props', props: { label: 'Costs' } });
    act(() => ports[0]?.onmessage?.({ data: { type: 'resize', height: 400 } } as MessageEvent));
    expect(frameOf().style.height).toBe('400px');
    act(() =>
      ports[0]?.onmessage?.({ data: { type: 'emit', event: 'selected', payload: { id: 'r1' } } } as MessageEvent),
    );
    expect(selected).toHaveBeenCalledWith({ id: 'r1' });
  });

  it('the 33rd frame on a page is unavailable without Retry', () => {
    const { Block } = harness();
    const ids = Array.from({ length: 33 }, (_, index) => `n${index}`);
    renderWithShell(
      <div>
        {ids.map((id) => (
          <Block key={id} {...nodeProps(id)} />
        ))}
      </div>,
    );
    expect(screen.getAllByTitle(KEY)).toHaveLength(32);
    expect(screen.getByTestId('view-node-n32-module-unavailable')).toBeInTheDocument();
    expect(screen.queryByTestId('view-node-n32-module-retry')).toBeNull();
  });
});
