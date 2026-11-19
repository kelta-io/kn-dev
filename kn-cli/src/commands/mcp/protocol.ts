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
