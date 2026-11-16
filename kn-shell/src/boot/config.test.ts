import { describe, expect, it, vi } from 'vitest';
import { ConfigError, hasSecureContext, loadShellConfig, parseShellConfig } from './config.ts';

const valid = { issuerBase: 'https://example.com/auth', clientId: 'kelta-platform', version: '0.1.0' };

describe('the runtime config', () => {
  it('accepts the entrypoint shape', () => {
    expect(parseShellConfig(valid)).toEqual(valid);
    expect(parseShellConfig({ ...valid, issuerBase: 'http://localhost:8080/auth' }).issuerBase).toBe(
      'http://localhost:8080/auth',
    );
    expect(parseShellConfig({ ...valid, issuerBase: 'http://auth.app.localhost:8080' }).issuerBase).toBe(
      'http://auth.app.localhost:8080',
    );
  });

  it('refuses an issuer base the entrypoint would refuse', () => {
    for (const issuerBase of [
      'http://example.com/auth',
      'https://example.com/auth/',
      'https://example.com/auth?x=1',
      'https://user:pw@example.com/auth',
      'example.com/auth',
      'javascript:alert(1)',
    ]) {
      expect(() => parseShellConfig({ ...valid, issuerBase })).toThrow(ConfigError);
    }
  });

  it('refuses a missing member or another shape', () => {
    expect(() => parseShellConfig(null)).toThrow(ConfigError);
    expect(() => parseShellConfig([])).toThrow(ConfigError);
    expect(() => parseShellConfig({ ...valid, clientId: 'a b' })).toThrow(ConfigError);
    expect(() => parseShellConfig({ ...valid, version: '' })).toThrow(ConfigError);
  });

  it('loads config.json with a timeout and no credentials', async () => {
    const fetchImpl = vi.fn(async () => new Response(JSON.stringify(valid), { status: 200 }));
    await expect(loadShellConfig(fetchImpl, 1000)).resolves.toEqual(valid);
    const [path, init] = fetchImpl.mock.calls[0] as unknown as [string, RequestInit];
    expect(path).toBe('/ui/shell/config.json');
    expect(init.signal).toBeInstanceOf(AbortSignal);
    expect(init.credentials).toBe('omit');
  });

  it('a failed load is a ConfigError', async () => {
    await expect(loadShellConfig(async () => new Response('', { status: 503 }), 1000)).rejects.toThrow(ConfigError);
    await expect(
      loadShellConfig(async () => {
        throw new TypeError('Failed to fetch');
      }, 1000),
    ).rejects.toThrow(ConfigError);
    await expect(loadShellConfig(async () => new Response('<html>', { status: 200 }), 1000)).rejects.toThrow(
      ConfigError,
    );
  });

  it('needs a secure context with crypto.subtle', () => {
    expect(hasSecureContext({ isSecureContext: true, crypto: { subtle: {} } as Crypto })).toBe(true);
    expect(hasSecureContext({ isSecureContext: false, crypto: { subtle: {} } as Crypto })).toBe(false);
    expect(hasSecureContext({ isSecureContext: true, crypto: {} as Crypto })).toBe(false);
  });
});
