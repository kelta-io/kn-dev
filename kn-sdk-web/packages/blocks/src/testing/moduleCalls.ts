/** A recording stand-in for `client.moduleRoute` (test only). */
import type { ApiClient } from '@kn/sdk';
import { vi } from 'vitest';
import type { FakeServer } from './fakeServer.ts';

export type ModuleCall = Parameters<ApiClient['moduleRoute']>[0];
export type ModuleAnswer = Awaited<ReturnType<ApiClient['moduleRoute']>>;

export function moduleAnswer(status: number, document: unknown): ModuleAnswer {
  const bytes = new TextEncoder().encode(document === undefined ? '' : JSON.stringify(document));
  return {
    status,
    headers: new Headers({ 'content-type': 'application/vnd.api+json' }),
    body: bytes.buffer as ArrayBuffer,
    requestId: null,
  };
}

/** The server with its client's `moduleRoute` answered by `answer`, and the calls it saw. */
export function withModuleRoutes(
  server: FakeServer,
  answer: (call: ModuleCall) => ModuleAnswer | Promise<ModuleAnswer>,
) {
  const moduleRoute = vi.fn((call: ModuleCall) => Promise.resolve(answer(call)));
  const client: ApiClient = { ...server.client, slug: server.client.slug, moduleRoute };
  return { server: { ...server, client }, moduleRoute };
}
