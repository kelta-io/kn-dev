/**
 * The loopback listener of a browser sign-in (spec p5/19 R1, R3, C3). Security path.
 *
 * It binds `127.0.0.1` only, on a port the OS picks or `--port`. Only a `GET` on
 * `/{slug}/auth/callback` with this sign-in's `state` ends it: with `code` the sign-in goes on,
 * with `error` it fails `AUTHORIZATION_DENIED`, with neither `INVALID_CALLBACK`. Anything else
 * (another path, another method, a wrong `state`) is answered `400` and the listener waits on, so
 * a local process that guesses the port cannot end a person's sign-in. No callback before the
 * deadline fails `LOGIN_TIMEOUT`. The listener closes on every outcome. Its pages send
 * `Cache-Control: no-store`, `Referrer-Policy: no-referrer` and no script.
 */
import { createServer, type IncomingMessage, type ServerResponse } from 'node:http';
import type { AddressInfo } from 'node:net';

import { CliError } from '../errors.ts';

export interface LoopbackOptions {
  slug: string;
  state: string;
  /** 0: the OS picks. */
  port: number;
  timeoutMs: number;
}

export interface Loopback {
  /** `http://127.0.0.1:<port>/<slug>/auth/callback`. */
  readonly redirectUri: string;
  /** The authorization code, or the sign-in's failure. */
  readonly code: Promise<string>;
  close(): void;
}

const PAGE_HEADERS = {
  'Content-Type': 'text/html; charset=utf-8',
  'Cache-Control': 'no-store',
  'Referrer-Policy': 'no-referrer',
  'Content-Security-Policy':
    "default-src 'none'; style-src 'unsafe-inline'; form-action 'none'; frame-ancestors 'none'",
  'X-Content-Type-Options': 'nosniff',
} as const;

function page(response: ServerResponse, status: number, title: string, text: string): void {
  const html = `<!doctype html><html lang="en"><head><meta charset="utf-8"><title>${title}</title></head><body style="font-family:sans-serif;margin:3rem"><h1>${title}</h1><p>${text}</p></body></html>`;
  response.writeHead(status, { ...PAGE_HEADERS, Connection: 'close' });
  response.end(html);
}

export function startLoopback(options: LoopbackOptions): Promise<Loopback> {
  const callbackPath = `/${options.slug}/auth/callback`;
  let settle: { resolve(code: string): void; reject(error: Error): void } | null = null;
  const code = new Promise<string>((resolve, reject) => {
    settle = { resolve, reject };
  });
  // The caller awaits `code`; an outcome before that must not be an unhandled rejection.
  code.catch(() => {});

  const server = createServer((request: IncomingMessage, response: ServerResponse) => {
    const url = new URL(request.url ?? '/', 'http://127.0.0.1');
    const state = url.searchParams.get('state');
    if (request.method !== 'GET' || url.pathname !== callbackPath || state !== options.state) {
      page(response, 400, 'Not this sign-in', 'This request is not the callback of the sign-in in progress.');
      return;
    }
    const error = url.searchParams.get('error');
    const value = url.searchParams.get('code');
    if (error !== null) {
      page(response, 400, 'Sign-in failed', 'The sign-in was not completed. Return to the terminal.');
      finish(new CliError('AUTHORIZATION_DENIED', `the issuer answered ${error.replace(/[^A-Za-z0-9_.-]/g, '')}`));
    } else if (value === null || value === '') {
      page(response, 400, 'Sign-in failed', 'The callback carried no code. Return to the terminal.');
      finish(new CliError('INVALID_CALLBACK', 'the callback carried no code'));
    } else {
      page(response, 200, 'Signed in', 'You can close this tab and return to the terminal.');
      finish(value);
    }
  });

  let timer: ReturnType<typeof setTimeout> | null = null;
  let closed = false;
  function close(): void {
    if (closed) return;
    closed = true;
    if (timer !== null) clearTimeout(timer);
    server.close();
    server.closeAllConnections();
  }
  function finish(outcome: string | Error): void {
    const s = settle;
    settle = null;
    // Close once the page is flushed.
    setImmediate(close);
    if (s === null) return;
    if (outcome instanceof Error) s.reject(outcome);
    else s.resolve(outcome);
  }

  return new Promise<Loopback>((resolve, reject) => {
    server.once('error', (error) => {
      reject(new CliError('INVALID_ARGUMENTS', `cannot listen on 127.0.0.1:${options.port}: ${error.message}`));
    });
    server.listen(options.port, '127.0.0.1', () => {
      const { port } = server.address() as AddressInfo;
      timer = setTimeout(() => {
        finish(new CliError('LOGIN_TIMEOUT', `no sign-in completed within ${Math.round(options.timeoutMs / 1000)} s`));
      }, options.timeoutMs);
      resolve({ redirectUri: `http://127.0.0.1:${port}${callbackPath}`, code, close });
    });
  });
}
