import type { McpAddress } from '../../http/module.ts';

/** What the CLI itself says in MCP (kn-dev spec p5/22): the `initialize` of `mcp install`'s check. */
export const PROTOCOL_VERSION = '2025-11-25';

export function initializeBody(id: number): string {
  return JSON.stringify({
    jsonrpc: '2.0',
    id,
    method: 'initialize',
    params: { protocolVersion: PROTOCOL_VERSION, capabilities: {}, clientInfo: { name: 'kelta', version: '1' } },
  });
}

/** `--admin` picks kn-mcp's admin address (kn-dev spec p8/41 R29); without it, the user address. */
export function addressOf(options: Readonly<Record<string, unknown>>): McpAddress {
  return options.admin === true ? 'admin' : 'user';
}

/** A `404`: an install from before the admin address has no such route (spec p8/41 R32). */
export function notInstalled(address: McpAddress): string {
  return address === 'admin'
    ? "kn-mcp's admin address is not on this tenant: kn-mcp is not installed, is disabled or needs an upgrade"
    : 'kn-mcp is not installed or is disabled on this tenant';
}
