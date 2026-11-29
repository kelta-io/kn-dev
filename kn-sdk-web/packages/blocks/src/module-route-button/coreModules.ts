/**
 * Test only: a core view's `http` whose module route calls go to a recording stand-in for
 * `client.moduleRoute` (the fake server's client has no session, so its own `moduleRoute` refuses
 * every call). The render read is answered here, an `/api/` read by `api`; every module call
 * goes through the web host's real `clientHttp`.
 */
import type { ApiClient } from '@kn/sdk';
import type { AnswerResult, Host, HttpEffect } from '@kn/ui-core';
import { viewRender } from '../testing/coreView.tsx';
import { createFakeServer } from '../testing/fakeServer.ts';
import { type ModuleAnswer, type ModuleCall, moduleAnswer } from '../testing/moduleCalls.ts';
import { clientHttp } from '../web/host.ts';

export { moduleAnswer };

export interface ModuleHttp {
  readonly http: Host['http'];
  /** The module route calls, in order. */
  readonly calls: ModuleCall[];
  /** The `/api/` requests, in order. */
  readonly reads: HttpEffect[];
}

/** A JSON:API answer for `api`. */
export function apiAnswer(status: number, body: unknown): AnswerResult {
  return {
    status,
    headers: { 'Content-Type': 'application/vnd.api+json' },
    body: { jsonapi: { version: '1.1' }, ...(body as object) },
  } as AnswerResult;
}

/** `answer` answers each module call; `definition` is the view, as `renderCoreView` takes it. */
export function moduleHttp(
  definition: Record<string, unknown>,
  answer: (call: ModuleCall) => ModuleAnswer | Promise<ModuleAnswer>,
  api: (effect: HttpEffect) => AnswerResult | undefined = () => undefined,
  name = 'acme.page',
): ModuleHttp {
  const calls: ModuleCall[] = [];
  const reads: HttpEffect[] = [];
  const base = createFakeServer({ collections: [], fieldTypes: [] }).client;
  const client: ApiClient = {
    ...base,
    slug: base.slug,
    moduleRoute: async (call) => {
      calls.push(call);
      return answer(call);
    },
  };
  const modules = clientHttp(client);
  const full = { schemaVersion: 1, state: {}, sources: {}, actions: {}, ...definition };
  return {
    calls,
    reads,
    http: (effect, signal) => {
      if (effect.path === `/api/ui-views/${name}/render`) {
        return Promise.resolve({ status: 200, headers: {}, body: viewRender(full, name, 'app') } as AnswerResult);
      }
      if (effect.path.startsWith('/modules/')) return modules(effect, signal);
      reads.push(effect);
      return Promise.resolve(api(effect) ?? apiAnswer(404, { errors: [{ status: '404' }] }));
    },
  };
}

/** A module call's JSON body. */
export function bodyOf(call: ModuleCall | undefined): unknown {
  return typeof call?.body === 'string' ? JSON.parse(call.body) : undefined;
}
