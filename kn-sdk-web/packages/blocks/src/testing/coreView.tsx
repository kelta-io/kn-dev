/**
 * Renders a view through the shared core (kn-dev spec p2/46 §7 PR 3) for block tests: the
 * committed WASM, the real `CoreView`, `clientHttp` over the fake server's real client, and a
 * fake socket that grants every watch. A test asserts on the DOM and on `server.requests`.
 */
import { createHash } from 'node:crypto';
import { readFileSync } from 'node:fs';
import path from 'node:path';
import { fileURLToPath } from 'node:url';
import { I18nProvider } from '@kn/ui';
import { CoreRuntime, type Host, loadUiCore, type OpenOptions, type OpenTarget } from '@kn/ui-core';
import { act, type RenderResult, render } from '@testing-library/react';
import type { ReactNode } from 'react';
import { vi } from 'vitest';
import uiCatalog from '../../../ui/catalog.json' with { type: 'json' };
import blocksCatalog from '../../catalog.json' with { type: 'json' };
import { CoreView } from '../view-runtime/CoreView.tsx';
import compiled from '../view-runtime/compiled.json' with { type: 'json' };
import type { ViewRegistry } from '../view-runtime/registry.tsx';
import { CoreRuntimeContext } from '../view-runtime/runtime.ts';
import { clientHttp } from '../web/host.ts';
import { createFakeServer, FAKE_SLUG, type FakeServer, type FakeServerOptions, jsonResponse } from './fakeServer.ts';
import { MESSAGES } from './render.tsx';

const here = path.dirname(fileURLToPath(import.meta.url));
const WASM = readFileSync(path.resolve(here, '../../../ui-core/wasm/kn_ui_core_wasm_bg.wasm'));

export const LIMITS = {
  maxBytes: 262144,
  maxNodes: 500,
  maxDepth: 32,
  maxSources: 12,
  maxActions: 64,
  maxSourceConcurrency: 4,
  maxSourcePageSize: 200,
  maxBindingSegments: 16,
  sourceTimeoutMs: 5000,
  maxActionsPerEvent: 8,
};

const A11Y = new Map<string, string>(
  [
    ...(uiCatalog as unknown as { key: string; a11y?: { pattern?: string } }[]),
    ...(blocksCatalog as unknown as { key: string; a11y?: { pattern?: string } }[]),
  ].map((entry) => [entry.key, entry.a11y?.pattern ?? 'none']),
);

/** The compiled table with each descriptor's `a11y` pattern: what the shell gives the core. */
export const CORE_CATALOG: readonly Record<string, unknown>[] = (compiled as unknown as Record<string, unknown>[]).map(
  (entry) => ({ ...entry, a11y: { pattern: A11Y.get(entry.key as string) ?? 'none' } }),
);

/** A component node at the catalog's version of `type`. */
export function component(
  id: string,
  type: string,
  props: Record<string, unknown> = {},
  extra: Record<string, unknown> = {},
): Record<string, unknown> {
  const entry = CORE_CATALOG.find((item) => item.key === type);
  return {
    id,
    kind: 'component',
    type,
    componentVersion: (entry?.version as string | undefined) ?? '1.0.0',
    props,
    slots: {},
    events: {},
    ...extra,
  };
}

/** A text node. */
export function text(id: string, value: unknown): Record<string, unknown> {
  return { id, kind: 'text', value };
}

export interface CoreViewOptions {
  /** The view's definition (`view.v1`). */
  readonly definition: Record<string, unknown>;
  readonly name?: string;
  readonly area?: 'app' | 'setup';
  /** The view's route parameters. */
  readonly params?: Readonly<Record<string, string>>;
  readonly open?: OpenOptions;
  /** A target other than the view (a route, or one component). */
  readonly target?: OpenTarget;
  readonly server?: FakeServerOptions;
  /** The UI manifest's members the view needs (routes, module routes, messages). */
  readonly manifest?: Record<string, unknown>;
  readonly context?: Record<string, unknown>;
  readonly registry?: ViewRegistry;
  readonly host?: Partial<Host>;
  readonly limits?: Partial<typeof LIMITS>;
  readonly wrap?: (children: ReactNode) => ReactNode;
}

export interface CoreViewHarness extends RenderResult {
  readonly server: FakeServer;
  readonly runtime: CoreRuntime;
  readonly host: Host & {
    readonly navigate: ReturnType<typeof vi.fn>;
    readonly toast: ReturnType<typeof vi.fn>;
    readonly openExternal: ReturnType<typeof vi.fn>;
  };
  /** Lets every pending answer reach the core. */
  settle(): Promise<void>;
}

/** A `view-renders` document for `definition`, as kn-core answers it. */
export function viewRender(
  definition: Record<string, unknown>,
  name: string,
  area: 'app' | 'setup',
  limits: Partial<typeof LIMITS> = {},
): unknown {
  const hash = createHash('sha256').update(JSON.stringify(definition)).digest('hex');
  return {
    jsonapi: { version: '1.1' },
    data: {
      type: 'view-renders',
      id: name,
      attributes: { contractVersion: 1, viewVersion: 1, area, contentHash: hash, definition },
      meta: {
        viewStamp: {
          authzRevision: '1',
          catalogGeneration: '1',
          limitGeneration: '1',
          globalGeneration: '1',
          subjectId: '0190a0c0-0000-7000-8000-000000000001',
          tenantId: '0190a0c0-0000-7000-8000-000000000002',
        },
        effectiveLimits: { ...LIMITS, ...limits },
      },
    },
  };
}

async function settle(): Promise<void> {
  for (let round = 0; round < 20; round++) {
    await act(async () => {
      await new Promise((resolve) => setTimeout(resolve, 0));
    });
  }
}

export async function renderCoreView(options: CoreViewOptions): Promise<CoreViewHarness> {
  const name = options.name ?? 'acme.page';
  const definition = { schemaVersion: 1, state: {}, sources: {}, actions: {}, ...options.definition };
  const render_ = viewRender(definition, name, options.area ?? 'app', options.limits);
  const base = options.server ?? { collections: [], fieldTypes: [] };
  const server = createFakeServer({
    ...base,
    intercept: async (request) => {
      if (request.method === 'GET' && request.path === `/api/ui-views/${name}/render`) {
        return jsonResponse(200, render_);
      }
      return base.intercept?.(request);
    },
  });
  const core = await loadUiCore(
    CORE_CATALOG,
    options.manifest ?? {},
    {
      now: new Date().toISOString(),
      timeZone: 'UTC',
      locale: 'en',
      weekStart: 1,
      renderer: 'web',
      capabilities: [],
      slug: FAKE_SLUG,
      ...options.context,
    },
    WASM,
  );
  let runtime: CoreRuntime | undefined;
  const host = {
    http: clientHttp(server.client),
    navigate: vi.fn(),
    openExternal: vi.fn(),
    toast: vi.fn(),
    confirm: vi.fn(() => Promise.resolve(true)),
    // The socket grants every watch at once.
    realtimeSend: vi.fn((frame: unknown) => {
      const sent = frame as { type?: string; subscriptionId?: string };
      if (sent.type === 'view.subscribe') {
        queueMicrotask(() =>
          runtime?.send({
            kind: 'realtime',
            frame: {
              type: 'view.subscribed',
              subscriptionId: sent.subscriptionId,
              watchGeneration: '0190a0c0-0000-7000-8000-0000000000aa',
              sequence: '1',
            },
          } as never),
        );
      }
    }),
    signedOut: vi.fn(),
    ...options.host,
  } as CoreViewHarness['host'];
  runtime = new CoreRuntime({ core, host });
  const target: OpenTarget = options.target ?? { view: name, ...(options.params ? { params: options.params } : {}) };
  const view = (
    <CoreRuntimeContext.Provider value={runtime}>
      <CoreView target={target} options={options.open} registry={options.registry} />
    </CoreRuntimeContext.Provider>
  );
  const result = render(
    <I18nProvider messages={MESSAGES}>{options.wrap === undefined ? view : options.wrap(view)}</I18nProvider>,
  );
  await settle();
  return { ...result, server, runtime, host, settle };
}
