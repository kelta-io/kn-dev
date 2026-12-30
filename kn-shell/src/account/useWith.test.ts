import { describe, expect, it } from 'vitest';
import catalog from './mcp-clients.json';
import { mcpEndpoint, renderSnippet, USE_WITH_CLIENTS } from './useWith.ts';

const VALUES = { origin: 'https://kelta.example', slug: 'acme', address: 'user', token: 'klt_abc' } as const;

describe('useWith (kn-dev spec p5/22 C16)', () => {
  it("renders each catalog client's http template", () => {
    expect(USE_WITH_CLIENTS.map((c) => c.id)).toEqual(
      catalog.clients.filter((c) => 'http' in c && c.http !== undefined).map((c) => c.id),
    );
    expect(USE_WITH_CLIENTS.map((c) => c.id)).not.toContain('claude-desktop');
    for (const client of USE_WITH_CLIENTS) {
      const text = renderSnippet(client, VALUES);
      expect(text, client.id).not.toContain('{url}');
      expect(text, client.id).not.toContain('{authorization}');
      expect(text, client.id).toContain('"Bearer klt_abc"');
      expect(text, client.id).toContain('"https://kelta.example/acme/modules/kn-mcp"');
    }
  });

  it('JSON values are escaped', () => {
    const client = USE_WITH_CLIENTS[0];
    if (client === undefined) throw new Error('no client');
    const text = renderSnippet(client, { ...VALUES, token: 'a"b\\c\n' });
    const parsed = JSON.parse(text) as Record<string, Record<string, { headers: { Authorization: string } }>>;
    const servers = Object.values(parsed)[0] ?? {};
    expect(servers['kn-acme']?.headers.Authorization).toBe('Bearer a"b\\c\n');
  });

  it('the document holds the entry at the pointer', () => {
    const vscode = USE_WITH_CLIENTS.find((c) => c.id === 'vscode');
    const cursor = USE_WITH_CLIENTS.find((c) => c.id === 'cursor');
    if (vscode === undefined || cursor === undefined) throw new Error('missing client');
    expect(JSON.parse(renderSnippet(vscode, VALUES))).toEqual({
      servers: {
        'kn-acme': {
          type: 'http',
          url: 'https://kelta.example/acme/modules/kn-mcp',
          headers: { Authorization: 'Bearer klt_abc' },
        },
      },
    });
    expect(JSON.parse(renderSnippet(cursor, VALUES))).toEqual({
      mcpServers: {
        'kn-acme': { url: 'https://kelta.example/acme/modules/kn-mcp', headers: { Authorization: 'Bearer klt_abc' } },
      },
    });
    expect(renderSnippet(cursor, VALUES)).toBe(JSON.stringify(JSON.parse(renderSnippet(cursor, VALUES)), null, 2));
  });

  it("url is the shell's origin and slug", () => {
    expect(mcpEndpoint('https://a.example', 'tenant-1', 'user')).toBe('https://a.example/tenant-1/modules/kn-mcp');
  });

  it('the admin address has its own URL and name (kn-dev spec p8/41 R29)', () => {
    const cursor = USE_WITH_CLIENTS.find((c) => c.id === 'cursor');
    if (cursor === undefined) throw new Error('missing client');
    expect(JSON.parse(renderSnippet(cursor, { ...VALUES, address: 'admin' }))).toEqual({
      mcpServers: {
        'kn-acme-admin': {
          url: 'https://kelta.example/acme/modules/kn-mcp/admin',
          headers: { Authorization: 'Bearer klt_abc' },
        },
      },
    });
  });
});
