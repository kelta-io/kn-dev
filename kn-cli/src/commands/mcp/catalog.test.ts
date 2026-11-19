import { lstatSync, readFileSync, readlinkSync } from 'node:fs';
import { fileURLToPath } from 'node:url';

import Ajv2020 from 'ajv/dist/2020.js';
import { describe, expect, it } from 'vitest';

import { CATALOG, renderArgv, renderStdioEntry } from './catalog.ts';

const SCHEMA = JSON.parse(
  readFileSync(new URL('../../../../kn-protocol/schemas/cli/mcp-clients.v1.schema.json', import.meta.url), 'utf-8'),
) as object;
const validate = new Ajv2020({ strict: true, allErrors: true }).compile(SCHEMA);
const clone = <T>(value: T): T => JSON.parse(JSON.stringify(value)) as T;

// biome-ignore lint/suspicious/noExplicitAny: parsed JSON in a test, read by member
type Json = Record<string, any>;

describe('the MCP client catalog (kn-dev spec p5/22 C11)', () => {
  it('the catalog matches mcp-clients.v1', () => {
    expect(validate(CATALOG), JSON.stringify(validate.errors)).toBe(true);
    expect(CATALOG.clients.map((c) => c.id)).toEqual(['claude-code', 'claude-desktop', 'cursor', 'vscode', 'generic']);
    // Read in place: the file beside catalog.ts is a symlink to kn-protocol's.
    const link = fileURLToPath(new URL('./mcp-clients.json', import.meta.url));
    expect(lstatSync(link).isSymbolicLink()).toBe(true);
    expect(readlinkSync(link)).toBe('../../../../kn-protocol/cli/mcp-clients.json');
  });

  it('placeholders are JSON values or whole argv elements', () => {
    const values = { command: '/opt/kelta', args: ['mcp', 'serve', '--profile', 'p'], env: {} };
    for (const client of CATALOG.clients) {
      const entry = renderStdioEntry(client.stdio.entry, values);
      expect(entry.command).toBe('/opt/kelta');
      expect(entry.args).toEqual(values.args);
      expect('env' in entry).toBe(false);
      expect(JSON.stringify(entry)).not.toMatch(/\{[a-z]+\}/);
      if (client.stdio.kind === 'command') {
        expect(client.stdio.add[0]?.startsWith('{')).toBe(false);
        const argv = renderArgv(client.stdio.add, { name: 'kn-p', entry: JSON.stringify(entry) });
        expect(argv).toContain('kn-p');
        expect(argv).toContain(JSON.stringify(entry));
        expect(argv.join(' ')).not.toMatch(/\{(name|entry)\}/);
      }
    }
    const withEnv = renderStdioEntry(CATALOG.clients[2]?.stdio.entry as never, {
      ...values,
      env: { KN_CONFIG_DIR: '/c' },
    });
    expect(withEnv.env).toEqual({ KN_CONFIG_DIR: '/c' });
  });

  it('an unknown placeholder, a placeholder inside text, a literal URL and an http entry without {url} or {authorization} are refused by the schema', () => {
    const edits: Array<(c: Json) => void> = [
      (c) => {
        c.clients[2].stdio.entry.env = '{token}';
      },
      (c) => {
        c.clients[0].stdio.add[5] = 'kn-{name}';
      },
      (c) => {
        c.clients[2].http.entry.url = 'https://elsewhere.example/mcp';
      },
      (c) => {
        delete c.clients[3].http.entry.url;
      },
      (c) => {
        delete c.clients[3].http.entry.headers.Authorization;
      },
      (c) => {
        c.clients[3].http.entry.headers.Authorization = 'Bearer {authorization}';
      },
    ];
    for (const edit of edits) {
      const copy = clone(CATALOG) as unknown as Json;
      edit(copy);
      expect(validate(copy)).toBe(false);
    }
  });
});
