/**
 * The MCP client catalog (kn-dev spec p5/22 C11): kn-protocol `cli/mcp-clients.json`, read in
 * place through the symlink beside this file and compiled into the binary. Security path: it
 * decides what a client runs and where its configuration is written. Placeholders are whole JSON
 * values or whole argv elements (the schema refuses anything else); this module only substitutes.
 */
import catalogJson from './mcp-clients.json' with { type: 'json' };

export type OsKey = 'darwin' | 'linux' | 'win32';

export interface StdioEntryTemplate {
  type?: string;
  command: '{command}';
  args: '{args}';
  env?: '{env}';
}

export type StdioTemplate =
  | {
      kind: 'file';
      scope: 'user' | 'project';
      paths: Partial<Record<OsKey, string>>;
      pointer: string;
      entry: StdioEntryTemplate;
    }
  | { kind: 'command'; add: readonly string[]; remove?: readonly string[]; entry: StdioEntryTemplate }
  | { kind: 'print'; entry: StdioEntryTemplate };

export interface HttpTemplate {
  file: string;
  pointer: string;
  entry: { type?: string; url: '{url}'; headers: { Authorization: '{authorization}' } };
}

export interface McpClient {
  id: string;
  title: string;
  stdio: StdioTemplate;
  http?: HttpTemplate;
}

export interface McpCatalog {
  catalogVersion: 1;
  clients: readonly McpClient[];
}

export const CATALOG = catalogJson as McpCatalog;

export function clientOf(id: string): McpClient | undefined {
  return CATALOG.clients.find((client) => client.id === id);
}

export interface StdioValues {
  command: string;
  args: readonly string[];
  env: Readonly<Record<string, string>>;
}

/** The stdio entry: `{command}`, `{args}`, `{env}` substituted; an empty `{env}` is left out. */
export function renderStdioEntry(template: StdioEntryTemplate, values: StdioValues): Record<string, unknown> {
  const out: Record<string, unknown> = {};
  for (const [key, value] of Object.entries(template)) {
    if (value === '{command}') out[key] = values.command;
    else if (value === '{args}') out[key] = [...values.args];
    else if (value === '{env}') {
      if (Object.keys(values.env).length > 0) out[key] = { ...values.env };
    } else out[key] = value;
  }
  return out;
}

/** An argv template: `{name}` and `{entry}` (the stdio entry as one JSON string) substituted. */
export function renderArgv(template: readonly string[], values: { name: string; entry: string }): string[] {
  return template.map((part) => (part === '{name}' ? values.name : part === '{entry}' ? values.entry : part));
}

/** A JSON pointer's segments (`/mcpServers` → `["mcpServers"]`). */
export function pointerSegments(pointer: string): string[] {
  return pointer
    .split('/')
    .slice(1)
    .map((segment) => segment.replaceAll('~1', '/').replaceAll('~0', '~'));
}
