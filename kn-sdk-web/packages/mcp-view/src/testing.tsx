/**
 * Test support (not part of the build): a fake MCP Apps host channel that records every message
 * the View sends, and a mount of the whole View over the committed UI core WASM.
 */
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { act, type RenderResult, render } from '@testing-library/react';
import { App, type AppOptions } from './app.tsx';
import { type Bridge, BridgeError } from './bridge.ts';
import { coreCatalog } from './catalog.ts';

const here = path.dirname(fileURLToPath(import.meta.url));
export const WASM = new Uint8Array(readFileSync(path.resolve(here, '../../ui-core/wasm/kn_ui_core_wasm_bg.wasm')));

/** One message the View sent. */
export interface Sent {
  readonly kind: 'request' | 'notification';
  readonly method: string;
  readonly params: unknown;
}

/** What the fake host answers a `view_request` with: a tool result, or a JSON-RPC error. */
export type Relay = (args: {
  method: string;
  path: string;
  query?: [string, string][];
}) =>
  | { readonly isError?: boolean; readonly structuredContent: unknown }
  | BridgeError
  | Promise<{ readonly isError?: boolean; readonly structuredContent: unknown } | BridgeError>;

/** What the fake host answers a `view_open` with (kn-dev spec p8/37 R19); without one it is unknown. */
export type Open = (args: Record<string, unknown>) => unknown;

export interface FakeHost extends Bridge {
  /** The `view_open` calls' arguments, in order. */
  readonly opened: Record<string, unknown>[];
  readonly sent: Sent[];
  /** The `view_request` calls, in order. */
  readonly relayed: { method: string; path: string; query?: [string, string][] }[];
  /** Sends the host's notification to the View. */
  emit(method: string, params: unknown): void;
}

export function fakeHost(
  relay: Relay,
  hostContext: unknown = { theme: 'light', locale: 'en-US', timeZone: 'UTC' },
  open?: Open,
): FakeHost {
  const listeners = new Map<string, Set<(params: unknown) => void>>();
  const sent: Sent[] = [];
  const relayed: FakeHost['relayed'] = [];
  const opened: FakeHost['opened'] = [];
  return {
    opened,
    sent,
    relayed,
    async request(method, params) {
      sent.push({ kind: 'request', method, params });
      if (method === 'ui/initialize') return { protocolVersion: '2026-01-26', hostContext };
      if (method === 'ui/open-link') return {};
      if (method === 'tools/call') {
        const call = params as { name: string; arguments: FakeHost['relayed'][number] };
        if (call.name === 'view_open' && open !== undefined) {
          const input = (params as { arguments: Record<string, unknown> }).arguments;
          opened.push(input);
          return open(input);
        }
        if (call.name !== 'view_request') throw new BridgeError(-32601, 'no such tool');
        relayed.push(call.arguments);
        const answer = await relay(call.arguments);
        if (answer instanceof BridgeError) throw answer;
        return { content: [], ...answer };
      }
      throw new BridgeError(-32601, `no ${method}`);
    },
    notify(method, params) {
      sent.push({ kind: 'notification', method, params });
    },
    on(method, listener) {
      let set = listeners.get(method);
      if (set === undefined) {
        set = new Set();
        listeners.set(method, set);
      }
      set.add(listener);
      return () => set.delete(listener);
    },
    emit(method, params) {
      for (const listener of listeners.get(method) ?? []) listener(params);
    },
  };
}

/** A `view_request` result (`view-result.v1` `$defs/relayResult`). */
export function relayed(status: number, body: unknown = null, headers: Record<string, string> = {}) {
  return { structuredContent: { status, headers, body } };
}

/** A `view_open` result (`view-open.v1` `$defs/result`). */
export function openedWith(answers: readonly unknown[], complete = true) {
  return { content: [], structuredContent: { contractVersion: 1, answers, complete } };
}

/** `show_view`'s result for `definition`. */
export function viewResult(definition: Record<string, unknown>, extra: Record<string, unknown> = {}) {
  return {
    content: [{ type: 'text', text: 'A view' }],
    structuredContent: {
      kind: 'kn-view',
      contractVersion: 1,
      title: 'Open jobs',
      definition: { schemaVersion: 1, state: {}, sources: {}, actions: {}, ...definition },
      params: {},
      workspace: { origin: 'https://kelta.test', slug: 'acme' },
      permissions: {
        data: {
          type: 'principal-permissions',
          id: 'u1',
          attributes: { systemPermissions: {}, objectPermissions: {}, fieldPermissions: {} },
        },
      },
      ...extra,
    },
  };
}

/** `show_report`'s result (kn-dev spec p11/03 R7) for `report`. */
export function reportResult(report: unknown, extra: Record<string, unknown> = {}) {
  const { definition: _definition, params: _params, ...shown } = viewResult({}).structuredContent;
  return {
    content: [{ type: 'text', text: 'A report' }],
    structuredContent: {
      ...shown,
      contractVersion: 4,
      title: 'Won deals',
      origin: 'report',
      routes: [],
      report,
      ...extra,
    },
  };
}

/** A component node at the kept catalog's version of `type`; `slots` hold the child nodes. */
export function node(
  id: string,
  type: string,
  props: Record<string, unknown> = {},
  slots: Record<string, readonly unknown[]> = {},
): Record<string, unknown> {
  const version = coreCatalog().find((entry) => entry.key === type)?.version ?? '1.0.0';
  return { id, kind: 'component', type, componentVersion: version, props, slots, events: {} };
}

export async function settle(rounds = 20): Promise<void> {
  for (let round = 0; round < rounds; round++) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

/** Mounts the View on `host` and lets it boot. */
export async function mountView(host: FakeHost, options: Partial<AppOptions> = {}): Promise<RenderResult> {
  const result = render(
    <App
      bridge={host}
      wasm={WASM}
      settings={{}}
      width={() => 800}
      applyTheme={(theme) => {
        document.documentElement.dataset.theme = theme;
      }}
      {...options}
    />,
  );
  await settle();
  return result;
}

/** A text node. */
export function text(id: string, value: string): Record<string, unknown> {
  return { id, kind: 'text', value };
}
