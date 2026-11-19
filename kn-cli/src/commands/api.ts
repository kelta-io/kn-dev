/**
 * `kelta api <METHOD> <path>` (spec p5/19 R13, C18, C19): one JSON:API request to the profile's
 * tenant, the answer printed verbatim. Security path: it confines the session's token.
 *
 * - The path starts with `/api/` and is joined under `<origin>/<slug>`. Refused (`INVALID_ARGUMENTS`,
 *   no request): an absolute URL, `//`, a `\`, a `.` or `..` segment, a percent-encoded `/`, `\` or
 *   `.`, a fragment, a control character.
 * - A `--header` named `Authorization`, `Cookie`, `Host`, `Kn-Assertion`, `Content-Length` or
 *   `Transfer-Encoding`, or holding a CR or LF, is refused.
 * - Methods `GET`, `HEAD`, `POST`, `PUT`, `PATCH`, `DELETE`; any other than `GET` or `HEAD` is
 *   dangerous (C19). A body defaults to `Content-Type: application/vnd.api+json`.
 * - Redirects are not followed (`http/fetch.ts`).
 */
import { readFileSync } from 'node:fs';

import { type CommandDefinition, confirm, PRINTED, stringOption } from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { CliError } from '../errors.ts';
import { failureOf, sendApi } from '../http/api.ts';

export const METHODS = ['GET', 'HEAD', 'POST', 'PUT', 'PATCH', 'DELETE'] as const;
const SAFE_METHODS = new Set(['GET', 'HEAD']);
const REFUSED_HEADERS = new Set([
  'authorization',
  'cookie',
  'host',
  'kn-assertion',
  'content-length',
  'transfer-encoding',
]);
const TOKEN = /^[!#$%&'*+.^_`|~0-9A-Za-z-]+$/;

function refuse(detail: string): CliError {
  return new CliError('INVALID_ARGUMENTS', detail);
}

/** Splits and checks a path argument; returns the path and its raw query. */
export function checkApiPath(raw: string): { path: string; query: string } {
  if (/^[A-Za-z][A-Za-z0-9+.-]*:/.test(raw)) throw refuse('the path is an absolute URL; pass a path under /api/');
  if (raw.startsWith('//')) throw refuse('the path starts with //');
  if (raw.includes('#')) throw refuse('the path carries a fragment');
  // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what it refuses
  if (/[\u0000- \u007f]/.test(raw)) throw refuse('the path holds a space or a control character');
  const at = raw.indexOf('?');
  const path = at === -1 ? raw : raw.slice(0, at);
  const query = at === -1 ? '' : raw.slice(at + 1);
  if (!path.startsWith('/api/')) throw refuse('the path must start with /api/');
  if (path.includes('\\')) throw refuse('the path holds a backslash');
  if (/%(2f|5c|2e)/i.test(path)) throw refuse('the path holds a percent-encoded /, \\ or .');
  const segments = path.split('/').slice(1);
  if (segments.some((segment) => segment === '' || segment === '.' || segment === '..')) {
    throw refuse('the path holds an empty, . or .. segment');
  }
  return { path, query };
}

export function checkMethod(raw: string): string {
  const method = raw.toUpperCase();
  if (!(METHODS as readonly string[]).includes(method)) throw refuse(`the method is one of ${METHODS.join(', ')}`);
  return method;
}

/** `Name: value` → a header; refuses the confining names and CR/LF. */
export function checkHeader(raw: string): [string, string] {
  if (/[\r\n]/.test(raw)) throw refuse('a --header holds a CR or LF');
  const at = raw.indexOf(':');
  if (at <= 0) throw refuse('a --header is Name:value');
  const name = raw.slice(0, at).trim();
  const value = raw.slice(at + 1).trim();
  if (!TOKEN.test(name)) throw refuse(`'${name}' is not a header name`);
  if (REFUSED_HEADERS.has(name.toLowerCase())) throw refuse(`the header ${name} is set by the CLI or not at all`);
  // biome-ignore lint/suspicious/noControlCharactersInRegex: control characters are what it refuses
  if (/[\u0000-\u0008\u000a-\u001f\u007f]/.test(value)) throw refuse(`the header ${name} holds a control character`);
  return [name, value];
}

async function readData(read: () => Promise<string>, raw: string): Promise<string> {
  let text: string;
  if (raw === '-') text = await read();
  else if (raw.startsWith('@')) {
    try {
      text = readFileSync(raw.slice(1), 'utf-8');
    } catch (error) {
      throw refuse(`--data ${raw}: ${error instanceof Error ? error.message : String(error)}`);
    }
  } else text = raw;
  try {
    JSON.parse(text);
  } catch {
    throw refuse('--data is not JSON');
  }
  return text;
}

export const api: CommandDefinition = {
  group: null,
  name: 'api',
  summary: "Send one request to the tenant's API and print the answer verbatim",
  arguments: [
    { name: 'method', description: METHODS.join(', '), required: true },
    { name: 'path', description: 'under /api/, with an optional query', required: true },
  ],
  options: [
    { flags: '--data <json>', description: 'the body: JSON, @file, or - for standard input' },
    { flags: '--header <name:value>', description: 'a request header (repeats)', repeat: true },
    { flags: '--yes', description: 'do not ask before a method other than GET or HEAD' },
  ],
  dangerous: true,
  requiresSession: true,
  examples: [
    { command: 'kelta api GET /api/me', description: 'the signed-in user' },
    {
      command: "kelta api GET '/api/<collection>?page[size]=5&sort=-createdAt'",
      description: 'the five newest records of a collection',
    },
    {
      command: 'kelta api POST /api/<collection> --data @<file> --yes',
      description: 'create a record from a JSON:API document in a file',
    },
  ],
  asks: (args) => !SAFE_METHODS.has(String(args[0]).toUpperCase()),
  async run(ctx, args, options) {
    const { rt } = ctx;
    const method = checkMethod(args[0] as string);
    const { path, query } = checkApiPath(args[1] as string);
    const rawHeaders = Array.isArray(options.header) ? (options.header as string[]) : [];
    const headers: Record<string, string> = {};
    for (const raw of rawHeaders) {
      const [name, value] = checkHeader(raw);
      headers[name] = value;
    }
    const data = stringOption(options, 'data');
    if (data !== undefined && SAFE_METHODS.has(method)) throw refuse(`a ${method} has no body`);
    if (!SAFE_METHODS.has(method)) await confirm(ctx, options.yes === true, `Send ${method} ${path}?`);
    const body = data === undefined ? undefined : await readData(() => rt.io.readStdin(), data);
    const connection = resolveConnection(rt, ctx.verbose, ctx.profile);
    const answer = await sendApi(rt, connection, ctx.verbose, {
      method,
      path,
      query,
      headers,
      ...(body === undefined ? {} : { body }),
    });
    if (answer.status < 200 || answer.status >= 300) throw failureOf(answer);
    if (method !== 'HEAD' && answer.body.byteLength > 0) {
      const text = answer.text();
      rt.io.out(text.endsWith('\n') ? text : `${text}\n`);
    }
    return PRINTED;
  },
};
