import { describe, expect, it } from 'vitest';

import { resolveConnection } from '../config/resolve.ts';
import type { CliError } from '../errors.ts';
import { FakePlatform, type FakeRuntime, fakeRuntime, json, SLUG } from '../testing/fakes.ts';
import { browserLogin } from '../testing/seed.ts';
import { type McpAddress, mcpNameHeader, moduleUrl, sendModule } from './module.ts';
import { verbose } from './verbose.ts';

async function signedIn(answer: (request: Request) => Response) {
  const platform = new FakePlatform();
  platform.extra = async (request) =>
    new URL(request.url).pathname.startsWith(`/${SLUG}/modules/`)
      ? answer(request)
      : new Response(null, { status: 599 });
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  if ((await browserLogin(rt)) !== 0) throw new Error('sign-in failed');
  rt.captured.err = '';
  rt.requests.length = 0;
  return { platform, rt };
}

const BODY = '{"jsonrpc":"2.0","id":1,"method":"tools/list"}';
const send = (
  rt: FakeRuntime,
  log = verbose(rt, false),
  extra: { address?: McpAddress; protocolVersion?: string; method?: string; name?: string } = {},
) =>
  sendModule(rt, resolveConnection(rt, log, undefined), log, {
    address: 'user',
    body: BODY,
    timeoutMs: 5000,
    ...extra,
  });

describe('sendModule (kn-dev spec p5/22 C7)', () => {
  it('the URL is <origin>/<slug>/modules/kn-mcp only', async () => {
    const { rt } = await signedIn(() => json({}));
    const connection = resolveConnection(rt, verbose(rt, false), undefined);
    expect(moduleUrl(connection, 'user').toString()).toBe(`https://kelta.example/${SLUG}/modules/kn-mcp`);
    await send(rt);
    expect(rt.requests.map((r) => `${r.method} ${r.url}`)).toEqual([
      `POST https://kelta.example/${SLUG}/modules/kn-mcp`,
    ]);
    expect(rt.requests[0]?.body).toBe(BODY);
  });

  // kn-dev spec p8/41 R29.
  it('only the two endpoints get the token', async () => {
    const { rt } = await signedIn(() => json({}));
    const connection = resolveConnection(rt, verbose(rt, false), undefined);
    const user = `https://kelta.example/${SLUG}/modules/kn-mcp`;
    await send(rt, verbose(rt, false), { address: 'user' });
    await send(rt, verbose(rt, false), { address: 'admin' });
    expect(rt.requests.map((r) => r.url)).toEqual([user, `${user}/admin`]);
    for (const request of rt.requests) expect(request.headers.authorization).toMatch(/^Bearer at_/);
    // Any other value, were one to get past the type, is the user address, never part of a URL.
    for (const other of ['', 'Admin', '../../api/users', 'https://elsewhere.example/', '__proto__']) {
      expect(moduleUrl(connection, other as McpAddress).toString(), other).toBe(user);
    }
  });

  it('no redirect', async () => {
    const { rt } = await signedIn(
      () => new Response(null, { status: 307, headers: { Location: 'https://elsewhere.example/' } }),
    );
    await expect(send(rt)).rejects.toMatchObject({ code: 'REDIRECT_REFUSED' } satisfies Partial<CliError>);
    expect(rt.requests).toHaveLength(1);
    expect(rt.requests[0]?.redirect).toBe('manual');
  });

  it('401 refreshes once', async () => {
    let calls = 0;
    let always401 = false;
    const { platform, rt } = await signedIn(() => {
      calls += 1;
      return calls === 1 || always401 ? json({ errors: [{ status: '401' }] }, 401) : json({ ok: true });
    });
    expect((await send(rt)).status).toBe(200);
    expect(platform.refreshCount).toBe(1);
    expect(calls).toBe(2);
    // A second 401 after the refresh is answered as is: no loop.
    always401 = true;
    calls = 0;
    expect((await send(rt)).status).toBe(401);
    expect(platform.refreshCount).toBe(2);
    expect(calls).toBe(2);
  });

  it('only the three headers', async () => {
    const { rt } = await signedIn(() => json({}));
    await send(rt);
    await send(rt, verbose(rt, false), { protocolVersion: '2025-11-25' });
    const [plain, versioned] = rt.requests;
    expect(Object.keys(plain?.headers ?? {}).sort()).toEqual(['accept', 'authorization', 'content-type']);
    expect(plain?.headers.accept).toBe('application/json, text/event-stream');
    expect(plain?.headers.authorization).toMatch(/^Bearer at_/);
    expect(versioned?.headers['mcp-protocol-version']).toBe('2025-11-25');
  });

  it('the MCP 2026-07-28 routing headers, when given', async () => {
    const { rt } = await signedIn(() => json({}));
    await send(rt, verbose(rt, false), { protocolVersion: '2026-07-28', method: 'tools/call', name: 'x' });
    const headers = rt.requests[0]?.headers ?? {};
    expect(Object.keys(headers).sort()).toEqual([
      'accept',
      'authorization',
      'content-type',
      'mcp-method',
      'mcp-name',
      'mcp-protocol-version',
    ]);
    expect(headers['mcp-method']).toBe('tools/call');
    expect(headers['mcp-name']).toBe('x');
  });

  it('mcpNameHeader: plain ASCII as is, anything else in the base64 sentinel form', () => {
    expect(mcpNameHeader('kn://records/a/1')).toBe('kn://records/a/1');
    expect(mcpNameHeader('ü')).toBe('=?base64?w7w=?=');
    expect(mcpNameHeader('=?base64?w7w=?=')).toBe('=?base64?PT9iYXNlNjQ/dzd3PT89?=');
  });

  it('--verbose redacts and prints no body', async () => {
    const { rt } = await signedIn(() => json({ secret: 'answer-body' }));
    await send(rt, verbose(rt, true));
    const bearer = rt.requests[0]?.headers.authorization?.replace('Bearer ', '') ?? '';
    expect(rt.captured.err).toContain(`POST https://kelta.example/${SLUG}/modules/kn-mcp`);
    expect(rt.captured.err).not.toContain(bearer);
    expect(rt.captured.err).not.toContain('tools/list');
    expect(rt.captured.err).not.toContain('answer-body');
  });
});
