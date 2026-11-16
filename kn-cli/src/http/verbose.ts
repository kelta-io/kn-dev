/**
 * `--verbose` (spec p5/19 C15). Security path: request lines and headers with `Authorization`
 * replaced by `[redacted]`; `Cookie` and `Set-Cookie` never printed; the bodies of issuer
 * requests and answers (token, refresh, revocation) never printed. A URL's query is printed
 * only for API requests (the issuer's carry no secret in the query either, but nothing is lost
 * by leaving them out).
 */
import type { Runtime } from '../runtime.ts';

const HIDDEN = new Set(['cookie', 'set-cookie']);

export interface Verbose {
  readonly enabled: boolean;
  request(method: string, url: string, headers: Record<string, string>): void;
  answer(status: number, headers: Headers): void;
  /** An issuer exchange: the request line and status only. */
  issuer(method: string, url: string, status: number | null): void;
}

export function headerLines(prefix: string, headers: Iterable<[string, string]>): string {
  let out = '';
  for (const [name, value] of headers) {
    const lower = name.toLowerCase();
    if (HIDDEN.has(lower)) continue;
    out += `${prefix} ${name}: ${lower === 'authorization' ? '[redacted]' : value}\n`;
  }
  return out;
}

export function verbose(rt: Pick<Runtime, 'io'>, enabled: boolean): Verbose {
  return {
    enabled,
    request(method, url, headers) {
      if (!enabled) return;
      rt.io.err(`> ${method} ${url}\n${headerLines('>', Object.entries(headers))}`);
    },
    answer(status, headers) {
      if (!enabled) return;
      rt.io.err(`< ${status}\n${headerLines('<', headers.entries())}`);
    },
    issuer(method, url, status) {
      if (!enabled) return;
      const u = new URL(url);
      rt.io.err(`> ${method} ${u.origin}${u.pathname} (issuer; body not shown)\n< ${status ?? 'no answer'}\n`);
    },
  };
}

export const QUIET: Verbose = {
  enabled: false,
  request() {},
  answer() {},
  issuer() {},
};
