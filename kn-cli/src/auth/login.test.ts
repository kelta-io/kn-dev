import { describe, expect, it } from 'vitest';

import { BASE, FakePlatform, fakeRuntime } from '../testing/fakes.ts';
import { authorizeUrlOf, cli, until } from '../testing/seed.ts';

/** Starts `auth login --no-browser` and returns the authorization URL it prints. */
async function authorizeUrl(extra: string[]): Promise<URL> {
  const platform = new FakePlatform();
  const rt = fakeRuntime({ handler: platform.handler, env: { KN_CREDENTIAL_STORE: 'file' } });
  const running = cli(rt, ['auth', 'login', '--base-url', BASE, '--no-browser', '--timeout', '10', ...extra]);
  const url = await until(() => authorizeUrlOf(rt.captured.err));
  // Finish the sign-in so the listener closes.
  const redirect = new URL(url.searchParams.get('redirect_uri') ?? '');
  redirect.search = new URLSearchParams({ code: 'c', state: url.searchParams.get('state') ?? '' }).toString();
  await globalThis.fetch(redirect);
  expect(await running).toBe(0);
  return url;
}

describe('auth login (kn-dev spec p9/13 R22)', () => {
  it('select-account sends prompt=select_account', async () => {
    const url = await authorizeUrl(['--select-account']);
    expect(url.searchParams.get('prompt')).toBe('select_account');
  });

  it('without the flag sends no prompt', async () => {
    const url = await authorizeUrl([]);
    expect(url.searchParams.has('prompt')).toBe(false);
  });

  it('select-account is refused with --with-token', async () => {
    const rt = fakeRuntime({ handler: new FakePlatform().handler, env: { KN_CREDENTIAL_STORE: 'file' } });
    rt.stdin = 'kpat_abc\n';
    expect(await cli(rt, ['auth', 'login', '--base-url', BASE, '--with-token', '--select-account'])).toBe(2);
    expect(rt.requests).toHaveLength(0);
  });
});
