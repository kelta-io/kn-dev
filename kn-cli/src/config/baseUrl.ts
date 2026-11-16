/**
 * Base URLs (spec p5/19 C29): `<origin>/<slug>` by `@kn/sdk`'s `parseBaseUrl` (spec p2/10), `https`,
 * or `http` only on a loopback host (H6). Any other value is `INVALID_ARGUMENTS` before a request.
 */
import { parseBaseUrl } from '@kn/sdk';

import { CliError } from '../errors.ts';

export interface BaseUrl {
  /** `<origin>/<slug>`, as stored in a profile. */
  readonly value: string;
  readonly origin: string;
  readonly slug: string;
}

export function readBaseUrl(value: string, what = '--base-url'): BaseUrl {
  const trimmed = value.trim().replace(/\/+$/, '');
  try {
    const { origin, slug } = parseBaseUrl(trimmed);
    return { value: `${origin}/${slug}`, origin, slug };
  } catch {
    throw new CliError(
      'INVALID_ARGUMENTS',
      `${what} must be <origin>/<slug>: https, or http only on a loopback host, with one workspace slug and no query`,
    );
  }
}

/** Loopback as spec p2/10 H6: `localhost`, `*.localhost`, `127.0.0.1`, `[::1]`. */
export function isLoopbackHost(hostname: string): boolean {
  const host = hostname.toLowerCase();
  return host === 'localhost' || host.endsWith('.localhost') || host === '127.0.0.1' || host === '[::1]';
}

/** `true` for an `https` URL, or an `http` one on a loopback host. */
export function isSecureUrl(value: string): boolean {
  let url: URL;
  try {
    url = new URL(value);
  } catch {
    return false;
  }
  if (url.username !== '' || url.password !== '') return false;
  return url.protocol === 'https:' || (url.protocol === 'http:' && isLoopbackHost(url.hostname));
}
