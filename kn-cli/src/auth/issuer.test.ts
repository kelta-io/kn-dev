import { describe, expect, it } from 'vitest';

import { readBaseUrl } from '../config/baseUrl.ts';
import { CliError } from '../errors.ts';
import { BASE, FakePlatform, fakeRuntime, ISSUER, json } from '../testing/fakes.ts';
import { cli } from '../testing/seed.ts';
import { chooseIssuer, discover } from './issuer.ts';

const base = readBaseUrl(BASE);

function codeOf(error: unknown): string {
  return error instanceof CliError ? error.code : String(error);
}

describe('the issuer (spec p5/19 C2)', () => {
  it('issuer from config.json and the slug', async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({ handler: platform.handler });
    expect(await chooseIssuer(rt, base, {})).toEqual({ issuer: ISSUER, clientId: 'kelta-cli' });
    expect(rt.requests[0]?.url).toBe('https://kelta.example/cli/config.json');
  });

  it("a profile's recorded issuer that moved is refused", async () => {
    const platform = new FakePlatform();
    const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    const { browserLogin } = await import('../testing/seed.ts');
    expect(await browserLogin(rt)).toBe(0);
    platform.extra = (request) =>
      new URL(request.url).pathname === '/cli/config.json'
        ? json({ issuerBase: 'https://moved.example/auth', clientId: 'kelta-cli', version: '1' })
        : new Response(null, { status: 599 });
    rt.captured.err = '';
    const code = await cli(rt, ['auth', 'login', '--base-url', BASE, '--no-browser', '--output', 'json']);
    expect(code).toBe(3);
    expect(rt.captured.err).toContain('ISSUER_MISMATCH');
    expect(rt.captured.err).not.toContain('authorize?');
  });

  it('--issuer overrides', async () => {
    const rt = fakeRuntime({ handler: () => new Response('no', { status: 500 }) });
    expect(await chooseIssuer(rt, base, { issuer: 'https://idp.example/x/', clientId: 'other' })).toEqual({
      issuer: 'https://idp.example/x',
      clientId: 'other',
    });
    expect(rt.requests).toHaveLength(0);
  });

  it('refuses a mismatched discovery issuer', async () => {
    const rt = fakeRuntime({
      handler: () =>
        json({ issuer: `${ISSUER}/else`, authorization_endpoint: `${ISSUER}/a`, token_endpoint: `${ISSUER}/t` }),
    });
    expect(codeOf(await discover(rt, ISSUER).catch((e: unknown) => e))).toBe('ISSUER_MISMATCH');
  });

  it('refuses http endpoints off loopback', async () => {
    const rt = fakeRuntime({
      handler: () =>
        json({ issuer: ISSUER, authorization_endpoint: 'http://kelta.example/a', token_endpoint: `${ISSUER}/t` }),
    });
    expect(codeOf(await discover(rt, ISSUER).catch((e: unknown) => e))).toBe('ISSUER_MISMATCH');
    const loopback = fakeRuntime({
      handler: () =>
        json({
          issuer: 'http://127.0.0.1:9/acme',
          authorization_endpoint: 'http://127.0.0.1:9/a',
          token_endpoint: 'http://localhost:9/t',
        }),
    });
    await expect(discover(loopback, 'http://127.0.0.1:9/acme')).resolves.toMatchObject({
      token: 'http://localhost:9/t',
      revocation: null,
    });
    await expect(chooseIssuer(rt, base, { issuer: 'http://idp.example/x', clientId: 'c' })).rejects.toMatchObject({
      code: 'ISSUER_MISMATCH',
    });
  });
});
