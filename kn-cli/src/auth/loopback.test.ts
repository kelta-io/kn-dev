import { createServer } from 'node:net';

import { describe, expect, it } from 'vitest';

import { CliError } from '../errors.ts';
import { startLoopback } from './loopback.ts';

const SLUG = 'acme';

async function freePort(): Promise<number> {
  return new Promise((resolve) => {
    const server = createServer();
    server.listen(0, '127.0.0.1', () => {
      const address = server.address();
      const port = typeof address === 'object' && address !== null ? address.port : 0;
      server.close(() => resolve(port));
    });
  });
}

function callback(redirectUri: string, params: Record<string, string>): URL {
  const url = new URL(redirectUri);
  url.search = new URLSearchParams(params).toString();
  return url;
}

describe('the loopback listener (spec p5/19 R1, C3)', () => {
  it('binds 127.0.0.1 only', async () => {
    const loopback = await startLoopback({ slug: SLUG, state: 's1', port: 0, timeoutMs: 5000 });
    try {
      const url = new URL(loopback.redirectUri);
      expect(url.hostname).toBe('127.0.0.1');
      expect(url.pathname).toBe(`/${SLUG}/auth/callback`);
      await expect(fetch(`http://localhost:${url.port}/`.replace('localhost', '[::1]'))).rejects.toThrow();
    } finally {
      loopback.close();
    }
  });

  it('--port binds that port', async () => {
    const port = await freePort();
    const loopback = await startLoopback({ slug: SLUG, state: 's1', port, timeoutMs: 5000 });
    try {
      expect(new URL(loopback.redirectUri).port).toBe(String(port));
    } finally {
      loopback.close();
    }
  });

  it('ignores other paths, methods and states', async () => {
    const loopback = await startLoopback({ slug: SLUG, state: 'right', port: 0, timeoutMs: 5000 });
    const wrongState = await fetch(callback(loopback.redirectUri, { code: 'c', state: 'wrong' }));
    expect(wrongState.status).toBe(400);
    const other = new URL(loopback.redirectUri);
    other.pathname = '/other';
    other.search = 'code=c&state=right';
    expect((await fetch(other)).status).toBe(400);
    expect(
      (await fetch(callback(loopback.redirectUri, { code: 'c', state: 'right' }), { method: 'POST' })).status,
    ).toBe(400);
    const done = await fetch(callback(loopback.redirectUri, { code: 'the-code', state: 'right' }));
    expect(done.status).toBe(200);
    await expect(loopback.code).resolves.toBe('the-code');
  });

  it('closes on every outcome', async () => {
    const outcomes: Array<[Record<string, string> | null, string]> = [
      [{ code: 'c', state: 's' }, 'ok'],
      [{ error: 'access_denied', state: 's' }, 'AUTHORIZATION_DENIED'],
      [{ state: 's' }, 'INVALID_CALLBACK'],
      [null, 'LOGIN_TIMEOUT'],
    ];
    for (const [params, expected] of outcomes) {
      const loopback = await startLoopback({ slug: SLUG, state: 's', port: 0, timeoutMs: params === null ? 50 : 5000 });
      if (params !== null) await fetch(callback(loopback.redirectUri, params));
      const outcome = await loopback.code.then(
        () => 'ok',
        (error: unknown) => (error instanceof CliError ? error.code : String(error)),
      );
      expect(outcome).toBe(expected);
      await new Promise((resolve) => setTimeout(resolve, 20));
      await expect(fetch(loopback.redirectUri)).rejects.toThrow();
    }
  });

  it('pages send no-store, no-referrer and no script', async () => {
    const loopback = await startLoopback({ slug: SLUG, state: 's', port: 0, timeoutMs: 5000 });
    const refused = await fetch(callback(loopback.redirectUri, { state: 'x' }));
    const done = await fetch(callback(loopback.redirectUri, { code: 'c', state: 's' }));
    for (const page of [refused, done]) {
      expect(page.headers.get('cache-control')).toBe('no-store');
      expect(page.headers.get('referrer-policy')).toBe('no-referrer');
      expect(page.headers.get('content-security-policy')).toContain("default-src 'none'");
      expect((await page.text()).toLowerCase()).not.toContain('<script');
    }
    await loopback.code;
  });
});
