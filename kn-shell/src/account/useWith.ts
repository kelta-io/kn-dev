// The created-token dialog's "use with an MCP client" snippet (kn-dev spec p5/22 C16, C17). Security
// path: it puts a minted token into text a person copies into a client's configuration file.
//
// - The templates are kn-protocol `cli/mcp-clients.json` (platform data, read in place through the
//   symlink beside this file and compiled into the bundle), never tenant settings. Only clients
//   with an `http` template are offered.
// - Placeholders are whole JSON values (the schema refuses anything else): `{url}` is always
//   `<the shell's origin>/<slug>/modules/kn-mcp`, or its `/admin` for the admin address (kn-dev spec
//   p8/41 R29), `{authorization}` is `Bearer <token>`. The value is built as an object and rendered with `JSON.stringify`, so no token or slug can break out of
//   its string.
// - The snippet is computed during render from the token in the dialog's state: nothing is stored.
import catalogJson from './mcp-clients.json';

export interface HttpTemplate {
  readonly file: string;
  readonly pointer: string;
  readonly entry: Readonly<Record<string, unknown>>;
}

export interface UseWithClient {
  readonly id: string;
  readonly title: string;
  readonly http: HttpTemplate;
}

interface CatalogClient {
  readonly id: string;
  readonly title: string;
  readonly http?: HttpTemplate;
}

/** The catalog's clients with an `http` template, in catalog order. */
export const USE_WITH_CLIENTS: readonly UseWithClient[] = (
  catalogJson as { readonly clients: readonly CatalogClient[] }
).clients.flatMap((client) =>
  client.http === undefined ? [] : [{ id: client.id, title: client.title, http: client.http }],
);

/** kn-mcp's two addresses: everyday work, and the workspace's setup (kn-dev spec p8/41 R14). */
export type McpAddress = 'user' | 'admin';

/** Each address and the permission that opens it, the default first. */
export const MCP_ADDRESSES: readonly { readonly id: McpAddress; readonly permission: string }[] = [
  { id: 'user', permission: 'KN_MCP__USE' },
  { id: 'admin', permission: 'KN_MCP__ADMIN' },
];

/** kn-mcp's endpoint for a workspace (spec p5/14 C6; p8/41 R14). */
export function mcpEndpoint(origin: string, slug: string, address: McpAddress): string {
  return `${origin}/${encodeURIComponent(slug)}/modules/kn-mcp${address === 'admin' ? '/admin' : ''}`;
}

/** The server's name in the client's configuration: `kn-<slug>`, with `-admin` as the CLI adds it. */
export function serverName(slug: string, address: McpAddress): string {
  return `kn-${slug}${address === 'admin' ? '-admin' : ''}`;
}

function substitute(value: unknown, values: Readonly<Record<string, string>>): unknown {
  if (typeof value === 'string') {
    return Object.hasOwn(values, value) ? values[value] : value;
  }
  if (Array.isArray(value)) {
    return value.map((item) => substitute(item, values));
  }
  if (typeof value === 'object' && value !== null) {
    return Object.fromEntries(Object.entries(value).map(([key, item]) => [key, substitute(item, values)]));
  }
  return value;
}

function pointerSegments(pointer: string): string[] {
  return pointer
    .split('/')
    .slice(1)
    .map((segment) => segment.replaceAll('~1', '/').replaceAll('~0', '~'));
}

/** The whole document: `{<pointer>: {<name>: <entry>}}`, two-space JSON. */
export function renderSnippet(
  client: UseWithClient,
  values: {
    readonly origin: string;
    readonly slug: string;
    readonly address: McpAddress;
    readonly token: string;
  },
): string {
  const entry = substitute(client.http.entry, {
    '{url}': mcpEndpoint(values.origin, values.slug, values.address),
    '{authorization}': `Bearer ${values.token}`,
  });
  let document: unknown = { [serverName(values.slug, values.address)]: entry };
  for (const segment of pointerSegments(client.http.pointer).reverse()) {
    document = { [segment]: document };
  }
  return JSON.stringify(document, null, 2);
}
