/**
 * Requests to kn-mcp's endpoint with the connection's credential (kn-dev spec p5/22 C7). Security
 * path: with `api.ts`, the only code that attaches `Authorization`.
 *
 * - The URL is exactly `<origin>/<slug>/modules/kn-mcp` (spec p5/14 C6): no flag, setting or
 *   message changes it, so the session's token reaches the tenant's API and this endpoint only.
 * - No redirect is followed (`fetch.ts`).
 * - A `401` refreshes once and resends once (spec p5/19 C1).
 * - `--verbose` prints the request line and headers with the token redacted, never a body.
 */
import type { Connection } from '../auth/session.ts';
import type { Runtime } from '../runtime.ts';
import { type Exchange, exchange } from './fetch.ts';
import type { Verbose } from './verbose.ts';

/** The one module endpoint the CLI sends a session's token to. */
export const MCP_MODULE = 'kn-mcp';

export interface ModuleRequest {
  /** The JSON-RPC message, as sent. */
  body: string;
  /** `MCP-Protocol-Version`, once `initialize` has been answered. */
  protocolVersion?: string;
  timeoutMs: number;
  signal?: AbortSignal;
}

export function moduleUrl(connection: Connection): URL {
  return new URL(`${connection.base.origin}/${connection.base.slug}/modules/${MCP_MODULE}`);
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
  const url = moduleUrl(connection);
  const once = async (): Promise<Exchange> => {
    const headers: Record<string, string> = {
      'Content-Type': 'application/json',
      Accept: 'application/json, text/event-stream',
    };
    if (req.protocolVersion !== undefined) headers['MCP-Protocol-Version'] = req.protocolVersion;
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
