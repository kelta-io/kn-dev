/**
 * Requests to kn-mcp's endpoints with the connection's credential (kn-dev spec p5/22 C7). Security
 * path: with `api.ts`, the only code that attaches `Authorization`.
 *
 * - The URL is exactly `<origin>/<slug>/modules/kn-mcp` or, for the admin address,
 *   `<origin>/<slug>/modules/kn-mcp/admin` (spec p8/41 R14, R29). A command picks one of the two
 *   by name; no flag's value, setting or message is part of the URL, so the session's token
 *   reaches the tenant's API and these two endpoints only.
 * - No redirect is followed (`fetch.ts`).
 * - A `401` refreshes once and resends once (spec p5/19 C1).
 * - Headers: `Content-Type`, `Accept`, `Authorization`, and the MCP headers the caller gives
 *   (`MCP-Protocol-Version`, `Mcp-Method`, `Mcp-Name`); no other.
 * - `--verbose` prints the request line and headers with the token redacted, never a body.
 */
import type { Connection } from '../auth/session.ts';
import type { Runtime } from '../runtime.ts';
import { type Exchange, exchange } from './fetch.ts';
import type { Verbose } from './verbose.ts';

/** The one module the CLI sends a session's token to. */
export const MCP_MODULE = 'kn-mcp';

/** kn-mcp's two addresses: everyday work, and the workspace's setup (kn-dev spec p8/41 R14). */
export type McpAddress = 'user' | 'admin';

export interface ModuleRequest {
  address: McpAddress;
  /** The JSON-RPC message, as sent. */
  body: string;
  /**
   * `MCP-Protocol-Version`: the message's own `_meta` version (MCP 2026-07-28), else the
   * `initialize` answer's (the 2025 revisions).
   */
  protocolVersion?: string;
  /** `Mcp-Method` (a 2026-07-28 message only; kn-dev spec p5/22 C7). */
  method?: string;
  /** `Mcp-Name`, as `mcpNameHeader` writes it (a 2026 `tools/call` or `resources/read` only). */
  name?: string;
  timeoutMs: number;
  signal?: AbortSignal;
}

const PLAIN_HEADER = /^[\x21-\x7e](?:[\x20-\x7e]*[\x21-\x7e])?$/;

/**
 * An `Mcp-Name` value (MCP 2026-07-28 → Streamable HTTP → routing headers; kn-dev spec p8/12 C3):
 * the name as is when it is printable ASCII with no edge whitespace and does not itself look like
 * the sentinel, else `=?base64?<RFC 4648 standard, padded, of its UTF-8>?=`.
 */
export function mcpNameHeader(value: string): string {
  const sentinel = value.startsWith('=?base64?') && value.endsWith('?=');
  if (PLAIN_HEADER.test(value) && !sentinel) return value;
  return `=?base64?${Buffer.from(value, 'utf8').toString('base64')}?=`;
}

/** Whether a value can be sent as a header as is (`Mcp-Method`). */
export function plainHeader(value: string): boolean {
  return PLAIN_HEADER.test(value);
}

/** One of the two fixed endpoints; anything but `admin` is the user address. */
export function moduleUrl(connection: Connection, address: McpAddress): URL {
  const path = address === 'admin' ? `${MCP_MODULE}/admin` : MCP_MODULE;
  return new URL(`${connection.base.origin}/${connection.base.slug}/modules/${path}`);
}

/**
 * `POST`s one MCP message with the connection's token. A lost answer throws `fetch.ts`'s
 * `LostAnswer`; an aborted one too.
 */
export async function sendModule(
  rt: Pick<Runtime, 'fetch'>,
  connection: Connection,
  log: Verbose,
  req: ModuleRequest,
): Promise<Exchange> {
  const url = moduleUrl(connection, req.address);
  const once = async (): Promise<Exchange> => {
    const headers: Record<string, string> = {
      'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream',
    };
    if (req.protocolVersion !== undefined) headers['MCP-Protocol-Version'] = req.protocolVersion;
    if (req.method !== undefined) headers['Mcp-Method'] = req.method;
    if (req.name !== undefined) headers['Mcp-Name'] = req.name;
    headers.Authorization = `Bearer ${await connection.token()}`;
    log.request('POST', url.toString(), headers);
    const answer = await exchange(rt, url, {
      method: 'POST',
      headers,
      body: req.body,
      timeoutMs: req.timeoutMs,
      ...(req.signal === undefined ? {} : { signal: req.signal }),
    });
    log.answer(answer.status, answer.headers);
    return answer;
  };
  const first = await once();
  if (first.status !== 401) return first;
  if (!(await connection.refreshAfterUnauthorized())) return first;
  return once();
}
