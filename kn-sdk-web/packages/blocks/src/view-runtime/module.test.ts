/** The view runtime's `module` adapter (kn-dev spec p6/06 C15), on the headless controller over a fake server. */
import type { ViewDefinition, ViewRenderDocumentEffectiveLimits } from '@kn/sdk';
import { describe, expect, it, vi } from 'vitest';
import { errorResponse, type FakeRequest, jsonResponse } from '../testing/fakeServer.ts';
import { id } from '../testing/fixtures.ts';
import { sampleServer } from '../testing/harness.tsx';
import { type InertAction, ViewController, type ViewPorts } from './controller.ts';
import { createModuleAdapter, MODULE_ERROR_MESSAGE } from './module.ts';

const LIMITS: ViewRenderDocumentEffectiveLimits = {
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

const CALLS = '/api/module-action-calls';

/** A page with a record source, a button whose click claims the record, then sets `done`. */
function claimPage(input: Readonly<Record<string, unknown>>, operation = 'kn-support.claim'): ViewDefinition {
  return {
    schemaVersion: 1,
    state: { done: { schema: { type: 'boolean' }, default: false } },
    sources: {
      task: { kind: 'record', activation: 'control', collection: 'tasks', id: { $route: 'id' }, select: ['title'] },
    },
    actions: {
      claim: { kind: 'invoke', adapter: 'module', operation, input },
      mark: { kind: 'setState', name: 'done', value: true },
    },
    nodes: [
      {
        kind: 'component',
        id: 'go',
        type: 'kn.button',
        componentVersion: '1.0.0',
        props: {},
        slots: {},
        events: { click: ['claim', 'mark'] },
      },
    ],
  } as unknown as ViewDefinition;
}

type Answer = (request: FakeRequest) => Response;

const output: Answer = () =>
  jsonResponse(201, {
    data: { type: 'module-action-calls', id: 'c1', attributes: { outcome: 'output', output: {}, error: null } },
  });

function setup(
  definition: ViewDefinition,
  answer: Answer = output,
  over: Partial<ViewPorts> = {},
): {
  readonly controller: ViewController;
  readonly calls: () => FakeRequest[];
  readonly reads: () => FakeRequest[];
  readonly reread: ReturnType<typeof vi.fn>;
} {
  const server = sampleServer({
    intercept: (request) => (request.path === CALLS ? answer(request) : undefined),
  });
  const reread = vi.fn();
  const controller = new ViewController(
    definition,
    LIMITS,
    { id: id(1) },
    {
      client: server.client,
      navigate: () => undefined,
      toast: () => undefined,
      message: () => undefined,
      loadFormula: () => Promise.reject(new Error('no formulas here')),
      formulaEnvironment: () => ({ now: '2026-11-22T00:00:00Z', tz: 'UTC' }),
      adapters: { module: createModuleAdapter() },
      reread,
      ...over,
    },
  );
  controller.start();
  return {
    controller,
    calls: () => server.requests.filter((request) => request.path === CALLS),
    reads: () => server.requests.filter((request) => request.method === 'GET' && request.path.startsWith('/api/tasks')),
    reread,
  };
}

const settled = () => new Promise((resolve) => setTimeout(resolve, 0));
const RECORD = { collection: 'tasks', id: { $route: 'id' } };

describe('module adapter (kn-dev spec p6/06 C15)', () => {
  it('collection and id name the record; every other member is a parameter', async () => {
    const page = setup(claimPage({ ...RECORD, note: 'mine', priority: 2 }));
    await page.controller.dispatch('go', 'click');
    const [call] = page.calls();
    expect(call?.method).toBe('POST');
    const body = call?.body as { data: { attributes: Record<string, unknown> } };
    expect(body).toEqual({
      data: {
        type: 'module-action-calls',
        attributes: {
          action: 'kn-support.claim',
          parameters: { note: 'mine', priority: 2 },
          idempotencyKey: expect.stringMatching(/^[A-Za-z0-9_.:-]{1,200}$/),
        },
        relationships: { record: { data: { type: 'tasks', id: id(1) } } },
      },
    });
    // The list went on.
    expect(page.controller.resolve({ $state: 'done' })).toEqual({ kind: 'value', value: true });
  });

  it('a call without a record sends no relationship', async () => {
    const page = setup(claimPage({ body: 'Hello' }));
    await page.controller.dispatch('go', 'click');
    expect(page.calls()[0]?.body).toEqual({
      data: {
        type: 'module-action-calls',
        attributes: { action: 'kn-support.claim', parameters: { body: 'Hello' }, idempotencyKey: expect.any(String) },
      },
    });
  });

  it('collection without id refuses the run before any call', async () => {
    const page = setup(claimPage({ collection: 'tasks' }));
    await page.controller.dispatch('go', 'click');
    expect(page.calls()).toHaveLength(0);
    expect(page.controller.actionFailure('go')).toEqual({ code: 'VIEW_ACTION_FAILED', retryable: false });
    expect(page.controller.resolve({ $state: 'done' })).toEqual({ kind: 'value', value: false });
  });

  it('each run sends a fresh idempotencyKey', async () => {
    const page = setup(claimPage(RECORD));
    await page.controller.dispatch('go', 'click');
    await page.controller.dispatch('go', 'click');
    const keys = page.calls().map((call) => (call.body as { data: { attributes: { idempotencyKey: string } } }).data);
    expect(keys).toHaveLength(2);
    expect(keys[0]?.attributes.idempotencyKey).not.toBe(keys[1]?.attributes.idempotencyKey);
  });

  it('outcome error stops the list and names the module message key', async () => {
    const page = setup(claimPage(RECORD), () =>
      jsonResponse(201, {
        data: {
          type: 'module-action-calls',
          id: 'c1',
          attributes: { outcome: 'error', output: null, error: { name: 'Support.ThreadClosed' } },
        },
      }),
    );
    await page.controller.dispatch('go', 'click');
    expect(page.controller.actionFailure('go')).toEqual({
      code: 'VIEW_ACTION_FAILED',
      retryable: false,
      message: {
        key: 'module.kn-support.errors.Support.ThreadClosed',
        fallback: MODULE_ERROR_MESSAGE,
        values: { name: 'Support.ThreadClosed' },
      },
    });
    expect(page.controller.resolve({ $state: 'done' })).toEqual({ kind: 'value', value: false });
    expect(page.reread).not.toHaveBeenCalled();
  });

  it('a 404 is VIEW_ADAPTER_UNAVAILABLE; any other failure VIEW_ACTION_FAILED; neither is retried', async () => {
    const missing = setup(claimPage(RECORD), () => errorResponse(404, 'NOT_FOUND', 'no such action'));
    await missing.controller.dispatch('go', 'click');
    expect(missing.controller.actionFailure('go')).toEqual({ code: 'VIEW_ADAPTER_UNAVAILABLE', retryable: false });
    expect(missing.calls()).toHaveLength(1);

    const down = setup(claimPage(RECORD), () => errorResponse(503, 'MODULE_UNAVAILABLE', 'later'));
    await down.controller.dispatch('go', 'click');
    expect(down.controller.actionFailure('go')).toEqual({ code: 'VIEW_ACTION_FAILED', retryable: false });
    expect(down.calls()).toHaveLength(1);
    await down.controller.retryAction('go');
    expect(down.calls()).toHaveLength(1);
  });

  it('outcome output reads the sources and the host lists again', async () => {
    const page = setup(claimPage(RECORD));
    await settled();
    expect(page.reads()).toHaveLength(1);
    await page.controller.dispatch('go', 'click');
    await settled();
    expect(page.reread).toHaveBeenCalledTimes(1);
    expect(page.reads()).toHaveLength(2);
    expect(page.controller.sourceStatus('task')).toMatchObject({ kind: 'value' });
  });

  it('a first-party operation is no module action', async () => {
    const page = setup(claimPage(RECORD, 'core.claim'));
    await page.controller.dispatch('go', 'click');
    expect(page.calls()).toHaveLength(0);
    expect(page.controller.actionFailure('go')).toEqual({ code: 'VIEW_ADAPTER_UNAVAILABLE', retryable: false });
  });

  it('is inert in preview', async () => {
    const inert = vi.fn<(action: InertAction) => void>();
    const page = setup(claimPage(RECORD), output, { inert });
    await page.controller.dispatch('go', 'click');
    expect(inert).toHaveBeenCalledWith('invoke');
    expect(page.calls()).toHaveLength(0);
  });
});
