/**
 * kn-mcp as a member's agent (spec p8/19 R21–R23): the endpoint, `tools/list` and `tools/call`,
 * driven as acceptance/platform-modules/support/mcp.ts drives them (spec p5/14). Not a test file.
 *
 * The endpoint is the module route `{base}/modules/kn-mcp`: MCP Streamable HTTP, stateless, so a
 * `POST` of one JSON-RPC request answers `200 text/event-stream` with one `message` event, the
 * response. The bearer token is the caller's own (an OIDC token or a PAT); kn-mcp then calls the
 * platform as a delegated request for that caller (spec p5/01), so these calls are "the caller's
 * agent". The route needs `KN_MCP__USE` (spec p5/14 C7): a custom profile gets it by a grant.
 *
 * kn-mcp is installed in tenant A by acceptance/gate/fixtures.sh from Phase 5 (spec p5/14 C22);
 * `mcpInstalled` says whether it is, and the cases that need it skip without it. Every bearer
 * token sent is in the run's secret inventory (support/run-secrets.ts).
 */
import { expect, type APIRequestContext } from '@playwright/test';

import { call, isRecord, resourcesOf, show, type Client } from './api';
import { registerSecret } from './run-secrets';

export const MCP_MODULE = 'kn-mcp';
export const MCP_PROTOCOL = '2025-11-25';

/** Whether kn-mcp is installed and enabled in the client's tenant. */
export async function mcpInstalled(request: APIRequestContext, client: Client): Promise<boolean> {
  const listed = await call(request, client, 'GET', `/api/tenant-modules?filter%5BmoduleId%5D=${MCP_MODULE}`);
  expect(listed.status, show(listed)).toBe(200);
  return resourcesOf(listed).some((install) => install.attributes.moduleId === MCP_MODULE && install.attributes.enabled !== false);
}

export interface McpAnswer {
  readonly status: number;
  readonly text: string;
  /** The JSON-RPC response: the SSE event's data, or the JSON body of an HTTP refusal; null when there is none. */
  readonly message: Record<string, unknown> | null;
}

function sseData(text: string): Record<string, unknown> | null {
  const events = text
    .split(/\r?\n\r?\n/)
    .map((block) =>
      block
        .split(/\r?\n/)
        .filter((line) => line.startsWith('data:'))
        .map((line) => line.slice(5).replace(/^ /, ''))
        .join('\n'),
    )
    .filter((data) => data !== '');
  if (events.length === 0) return null;
  const parsed: unknown = JSON.parse(events[events.length - 1]);
  return isRecord(parsed) ? parsed : null;
}

let nextId = 1;

/** kn-mcp's two addresses (spec p8/41 R15): everyday work, or the workspace's setup. */
export type McpAddress = 'user' | 'admin';

/** One JSON-RPC request to the client's kn-mcp endpoint; asserts nothing. */
export async function mcp(
  request: APIRequestContext,
  client: Client,
  method: string,
  params?: Record<string, unknown>,
  address: McpAddress = 'user',
): Promise<McpAnswer> {
  const body: Record<string, unknown> = { jsonrpc: '2.0', id: nextId++, method };
  if (params !== undefined) body.params = params;
  const headers: Record<string, string> = {
    Accept: 'application/json, text/event-stream',
    'Content-Type': 'application/json',
    'MCP-Protocol-Version': MCP_PROTOCOL,
  };
  if (client.token !== null) headers.Authorization = `Bearer ${registerSecret(client.token)}`;
  const response = await request.fetch(`${client.base}/modules/${MCP_MODULE}${address === 'admin' ? '/admin' : ''}`, {
    method: 'POST',
    headers,
    data: Buffer.from(JSON.stringify(body), 'utf8'),
    failOnStatusCode: false,
    maxRedirects: 0,
  });
  const text = await response.text();
  let message: Record<string, unknown> | null = null;
  if ((response.headers()['content-type'] ?? '').startsWith('text/event-stream')) {
    message = sseData(text);
  } else if (text.trim() !== '') {
    try {
      const parsed: unknown = JSON.parse(text);
      message = isRecord(parsed) ? parsed : null;
    } catch {
      message = null;
    }
  }
  return { status: response.status(), text, message };
}

/** The `result` of a `200` answer's successful JSON-RPC response. */
function resultOf(answer: McpAnswer, method: string): Record<string, unknown> {
  expect(answer.status, `${method}: ${answer.status} ${answer.text}`).toBe(200);
  expect(answer.message?.error, answer.text).toBeUndefined();
  expect(isRecord(answer.message?.result), answer.text).toBe(true);
  return answer.message?.result as Record<string, unknown>;
}

export interface Tool {
  readonly name: string;
  readonly inputSchema: Record<string, unknown>;
}

/** `tools/list`'s tools, or null while the endpoint does not answer `200` (a grant not yet converged). */
export async function catalog(request: APIRequestContext, client: Client): Promise<Tool[] | null> {
  const answer = await mcp(request, client, 'tools/list');
  if (answer.status !== 200 || !isRecord(answer.message?.result)) return null;
  const tools = answer.message.result.tools;
  return Array.isArray(tools) ? (tools.filter(isRecord) as unknown as Tool[]) : null;
}

/** The `enum` of `property` in `tool`'s input schema, or [] when the tool or the enum is absent. */
export function enumOf(tools: readonly Tool[], tool: string, property: string): string[] {
  const properties = tools.find((entry) => entry.name === tool)?.inputSchema.properties;
  if (!isRecord(properties) || !isRecord(properties[property])) return [];
  const values = properties[property].enum;
  return Array.isArray(values) ? values.map(String) : [];
}

export interface ToolResult {
  readonly isError: boolean;
  readonly structuredContent: Record<string, unknown>;
}

/** `tools/call` of `name`; returns the tool result, which may be a tool error. */
export async function callTool(
  request: APIRequestContext,
  client: Client,
  name: string,
  args: Record<string, unknown>,
  address: McpAddress = 'user',
): Promise<ToolResult> {
  const result = resultOf(await mcp(request, client, 'tools/call', { name, arguments: args }, address), `tools/call ${name}`);
  return {
    isError: result.isError === true,
    structuredContent: isRecord(result.structuredContent) ? result.structuredContent : {},
  };
}

/** Asserts a successful tool result; returns its structured content (the platform's JSON:API document). */
export function documentOf(result: ToolResult): Record<string, unknown> {
  expect(result.isError, JSON.stringify(result.structuredContent)).toBe(false);
  return result.structuredContent;
}
