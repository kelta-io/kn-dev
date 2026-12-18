import { createHash } from 'node:crypto';
import { mkdtemp, readFile, rm, writeFile } from 'node:fs/promises';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { createApiClient } from '../http/client.ts';
import vectors from '../schemas/canonical-vectors.json' with { type: 'json' };
import { canonicalJson } from './canonical.ts';
import { main } from './cli.ts';
import { schemasFromApi, schemasFromDir, schemasFromOpenApiDocument } from './sources.ts';

const directories: string[] = [];
async function directory() {
  const path = await mkdtemp(join(tmpdir(), 'kn-sdk-types-'));
  directories.push(path);
  return path;
}
afterEach(async () => {
  await Promise.all(directories.splice(0).map((path) => rm(path, { recursive: true, force: true })));
  vi.restoreAllMocks();
});

describe('canonical schema hashes', () => {
  it.each(vectors.vectors)('$name', ({ input, compact }) => {
    expect(canonicalJson(input)).toBe(compact);
  });
  it('preserves literal backslash-u text and negative zero', () => {
    expect(canonicalJson('{"text":"\\\\u001f","zero":-0}')).toBe('{"text":"\\\\u001f","zero":-0.0}');
    expect(() => canonicalJson('1e999')).toThrow('non-finite');
    expect(() => canonicalJson('"\\ud800"')).toThrow('Unicode');
  });
});

describe('schema sources', () => {
  it('reads every schema in a directory by its declared name with a canonical hash', async () => {
    const path = await directory();
    const source = '{"x-kn-type":"orders","properties":{"amount":{"minimum":100.0}},"type":"object"}';
    await writeFile(join(path, 'unrelated.schema.json'), source);
    await writeFile(join(path, 'ignore.txt'), 'not JSON');
    const schemas = await schemasFromDir(path);
    expect(schemas).toHaveLength(1);
    expect(schemas[0]?.name).toBe('orders');
    expect(schemas[0]?.schemaHash).toBe(createHash('sha256').update(canonicalJson(source)).digest('hex'));
    expect(await readFile(join(path, 'unrelated.schema.json'), 'utf8')).toBe(source);
    await writeFile(join(path, 'bad.schema.json'), '{}');
    await expect(schemasFromDir(path)).rejects.toThrow('x-kn-type');
  });
  it('follows every API page and requests only schema source attributes', async () => {
    const calls: string[] = [];
    const fetch = vi.fn(async (url: RequestInfo | URL) => {
      calls.push(String(url));
      const name = calls.length === 1 ? 'orders' : 'accounts';
      return new Response(
        JSON.stringify({
          data: [
            {
              type: 'collection-definitions',
              id: name,
              attributes: { name, schema: { type: 'object' }, schemaHash: `hash-${name}` },
            },
          ],
          links: { next: calls.length === 1 ? '/acme/api/collection-definitions?page[number]=2' : null },
        }),
        { headers: { 'Content-Type': 'application/vnd.api+json' } },
      );
    });
    const client = createApiClient({ origin: 'https://app.example', slug: 'acme', timeoutMs: () => 1000, fetch });
    expect((await schemasFromApi(client)).map((input) => input.schemaHash)).toEqual(['hash-orders', 'hash-accounts']);
    expect(new URL(calls[0] ?? '').searchParams.get('fields[collection-definitions]')).toBe('name,schema,schemaHash');
    expect(calls).toHaveLength(2);
  });
});

describe('generator CLI', () => {
  it('writes types and checks freshness without modifying stale output', { timeout: 15_000 }, async () => {
    vi.spyOn(console, 'log').mockImplementation(() => {});
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const path = await directory();
    await writeFile(join(path, 'orders.schema.json'), '{"x-kn-type":"orders","properties":{"name":{"type":"string"}}}');
    const output = join(path, 'types.ts');
    const args = ['--schemas', path, '--out', output];
    expect(await main(args, {})).toBe(0);
    expect(await readFile(output, 'utf8')).toContain('OrdersRecord');
    expect(await main([...args, '--check'], {})).toBe(0);
    await writeFile(output, 'stale');
    expect(await main([...args, '--check'], {})).toBe(1);
    expect(await readFile(output, 'utf8')).toBe('stale');
    await rm(output);
    expect(await main([...args, '--check'], {})).toBe(1);
    await expect(readFile(output)).rejects.toMatchObject({ code: 'ENOENT' });
  });
  it('refuses missing tokens and usage errors before any request', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const fetch = vi.spyOn(globalThis, 'fetch');
    expect(await main(['--base-url', 'https://app.example/acme', '--out', 'unused.ts'], {})).toBe(2);
    expect(await main(['--schemas', 'dir', '--base-url', 'https://app.example/acme', '--out', 'unused.ts'], {})).toBe(
      2,
    );
    expect(await main(['--token', 'secret', '--out', 'unused.ts'], {})).toBe(2);
    expect(await main(['--schemas', 'dir', '--out', 'unused.ts', '--check', '--check'], {})).toBe(2);
    expect(await main(['--base-url', 'http://remote.example/acme', '--out', 'unused.ts'], { KN_TOKEN: 'secret' })).toBe(
      2,
    );
    expect(fetch).not.toHaveBeenCalled();
  });
  it('redacts a token even if a schema name echoes it in a success summary', async () => {
    const logged = vi.spyOn(console, 'log').mockImplementation(() => {});
    const token = 'test-only-echo-token';
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(
      new Response(JSON.stringify({ data: [{ attributes: { name: token, schema: {}, schemaHash: 'x' } }] }), {
        headers: { 'Content-Type': 'application/vnd.api+json' },
      }),
    );
    const path = await directory();
    expect(
      await main(['--base-url', 'https://app.example/acme', '--out', join(path, 'types.ts')], { KN_TOKEN: token }),
    ).toBe(0);
    expect(logged.mock.calls.flat().join(' ')).not.toContain(token);
    expect(logged.mock.calls.flat().join(' ')).toContain('[redacted]');
  });

  it('classifies generation errors and never logs a PAT echoed by the server', async () => {
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const logged = vi.spyOn(console, 'error').mockImplementation(() => {});
    const token = 'test-only-cli-token';
    vi.spyOn(globalThis, 'fetch').mockResolvedValue(
      new Response(JSON.stringify({ data: [{ attributes: { name: `${token}!`, schema: {}, schemaHash: 'x' } }] }), {
        headers: { 'Content-Type': 'application/vnd.api+json' },
      }),
    );
    const path = await directory();
    expect(
      await main(
        ['--base-url', 'https://app.example/acme', '--token-env', 'CUSTOM_TOKEN', '--out', join(path, 'types.ts')],
        { CUSTOM_TOKEN: token },
      ),
    ).toBe(1);
    expect(logged.mock.calls.flat().join(' ')).not.toContain(token);
    expect(logged.mock.calls.flat().join(' ')).toContain('[redacted]');
  });
});

describe('tenant OpenAPI source (kn-dev spec p10/15 R24)', () => {
  // What `GET /api/openapi.json` answers: not JSON:API, so a plain read of it is refused.
  const OPENAPI = 'application/vnd.oai.openapi+json;version=3.1.0';
  const schema = {
    'x-kn-type': 'orders',
    type: 'object',
    properties: {
      title: { type: 'string', maxLength: 80, 'x-kn-field-type': 'STRING' },
      customer: { type: 'string', 'x-kn-field-type': 'LOOKUP', 'x-kn-ref': { type: 'accounts', by: 'id' } },
      status: { $ref: '#/$defs/status' },
    },
    $defs: { status: { enum: ['open', 'closed'] } },
  };
  const hash = 'a'.repeat(64);
  const document = {
    openapi: '3.1.0',
    components: {
      schemas: {
        Orders: { type: 'object' },
        OrdersAttributes: {
          type: 'object',
          'x-kn-type': 'orders',
          'x-kn-schema-hash': hash,
          'x-kn-relationship-properties': { customer: schema.properties.customer },
          properties: {
            title: schema.properties.title,
            status: { $ref: '#/components/schemas/Orders_status' },
          },
        },
        Orders_status: schema.$defs.status,
        Error: { type: 'object' },
      },
    },
  };
  it('rebuilds the schema `collection-definitions` serves, so the types are the same', () => {
    const [orders, ...rest] = schemasFromOpenApiDocument(document);
    expect(rest).toEqual([]);
    expect(orders?.name).toBe('orders');
    expect(orders?.schemaHash).toBe(hash);
    expect(orders?.schema.properties).toEqual(schema.properties);
    expect(orders?.schema.$defs).toEqual(schema.$defs);
  });
  it('--from-openapi reads /api/openapi.json, writes the types and checks them (R24)', async () => {
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const fetched = vi
      .spyOn(globalThis, 'fetch')
      .mockImplementation(async () => new Response(JSON.stringify(document), { headers: { 'Content-Type': OPENAPI } }));
    const path = await directory();
    const out = join(path, 'types.ts');
    expect(await main(['--from-openapi', 'https://app.example/acme', '--out', out], { KN_TOKEN: 'secret' })).toBe(0);
    expect(String(fetched.mock.calls[0]?.[0])).toContain('/acme/api/openapi.json');
    expect(await readFile(out, 'utf8')).toContain('Orders');
    expect(
      await main(['--from-openapi', 'https://app.example/acme', '--out', out, '--check'], { KN_TOKEN: 'secret' }),
    ).toBe(0);
    await writeFile(out, 'stale');
    vi.spyOn(console, 'error').mockImplementation(() => {});
    expect(
      await main(['--from-openapi', 'https://app.example/acme', '--out', out, '--check'], { KN_TOKEN: 'secret' }),
    ).toBe(1);
  });
  it('--from-openapi is refused with --base-url or --schemas, with no token and with no output', async () => {
    vi.spyOn(console, 'error').mockImplementation(() => {});
    const fetched = vi.spyOn(globalThis, 'fetch');
    const from = ['--from-openapi', 'https://app.example/acme'];
    expect(await main([...from, '--base-url', 'https://app.example/acme', '--out', 'x.ts'], { KN_TOKEN: 't' })).toBe(2);
    expect(await main([...from, '--schemas', 'dir', '--out', 'x.ts'], { KN_TOKEN: 't' })).toBe(2);
    expect(await main([...from, '--out', 'x.ts'], {})).toBe(2);
    expect(await main(from, { KN_TOKEN: 't' })).toBe(2);
    expect(
      await main([...from, '--from-openapi', 'https://other.example/acme', '--out', 'x.ts'], { KN_TOKEN: 't' }),
    ).toBe(2);
    expect(fetched).not.toHaveBeenCalled();
  });
  it('a document that is not the tenant OpenAPI one fails the run and never echoes the token', async () => {
    vi.spyOn(console, 'log').mockImplementation(() => {});
    const logged = vi.spyOn(console, 'error').mockImplementation(() => {});
    vi.spyOn(globalThis, 'fetch').mockImplementation(
      async () => new Response(JSON.stringify({ openapi: '3.1.0' }), { headers: { 'Content-Type': OPENAPI } }),
    );
    const path = await directory();
    expect(
      await main(['--from-openapi', 'https://app.example/acme', '--out', join(path, 'types.ts')], {
        KN_TOKEN: 'test-only-token',
      }),
    ).toBe(1);
    expect(logged.mock.calls.flat().join(' ')).toContain('components.schemas');
    expect(logged.mock.calls.flat().join(' ')).not.toContain('test-only-token');
  });
  it('refuses a collection with no hash and a document with no schemas', () => {
    expect(() => schemasFromOpenApiDocument({})).toThrow('components.schemas');
    expect(() =>
      schemasFromOpenApiDocument({ components: { schemas: { XAttributes: { 'x-kn-type': 'x' } } } }),
    ).toThrow('x-kn-schema-hash');
  });
});
