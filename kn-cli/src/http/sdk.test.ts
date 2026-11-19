import { existsSync, mkdirSync, readdirSync, readFileSync, statSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';
import { resolveConnection } from '../config/resolve.ts';
import { fakeRuntime, SLUG } from '../testing/fakes.ts';
import { errorCode, SCHEMA, sdkWorld } from '../testing/sdk.ts';
import { cli } from '../testing/seed.ts';
import { sdkClient } from './sdk.ts';
import { verbose } from './verbose.ts';

describe("kelta sdk types' adapter (kn-dev spec p5/22 C15)", () => {
  it('requests go through sendApi only', async () => {
    const { rt } = await sdkWorld();
    const log = verbose(rt, false);
    const client = sdkClient(rt, resolveConnection(rt, log, undefined), log);
    expect(client.slug).toBe(SLUG);
    const answer = await client.get<{ data: unknown[] }>('/api/collection-definitions', { query: { 'page[size]': 1 } });
    expect(answer.status).toBe(200);
    expect(rt.requests[0]?.url).toBe(`https://kelta.example/${SLUG}/api/collection-definitions?page%5Bsize%5D=1`);
    expect(() => client.post('/api/x', {})).toThrow(/only reads/);
    expect(() => client.patch('/api/x', {})).toThrow(/only reads/);
    expect(() => client.delete('/api/x')).toThrow(/only reads/);
    await expect(async () => client.get('/auth/acme/oauth2/token' as '/api/x')).rejects.toThrow();
    expect(rt.requests).toHaveLength(1);
  });

  it('--check exit codes', async () => {
    const { rt, cwd } = await sdkWorld();
    expect(await cli(rt, ['sdk', 'types', '--check'])).toBe(1);
    expect(errorCode(rt)).toBe('TYPES_STALE');
    expect(existsSync(path.join(cwd, 'kn-types.ts'))).toBe(false);
    expect(await cli(rt, ['sdk', 'types'])).toBe(0);
    rt.captured.out = '';
    expect(await cli(rt, ['sdk', 'types', '--check', '--output', 'json'])).toBe(0);
    expect(JSON.parse(rt.captured.out).changed).toBe(false);
  });

  it('TYPES_GENERATION_FAILED carries the messages', async () => {
    const rt = fakeRuntime();
    const dir = path.join(rt.process.cwd(), 'schemas');
    mkdirSync(dir, { recursive: true });
    writeFileSync(path.join(dir, 'a.schema.json'), JSON.stringify({ type: 'object' }));
    expect(await cli(rt, ['sdk', 'types', '--schemas', dir])).toBe(1);
    expect(errorCode(rt)).toBe('TYPES_GENERATION_FAILED');
    expect(rt.captured.err).toContain('Missing x-kn-type in a.schema.json');
    writeFileSync(path.join(dir, 'a.schema.json'), '{');
    expect(await cli(rt, ['sdk', 'types', '--schemas', dir])).toBe(1);
    expect(errorCode(rt)).toBe('TYPES_GENERATION_FAILED');
  });

  it('--schemas needs no session', async () => {
    const rt = fakeRuntime();
    const dir = path.join(rt.process.cwd(), 'schemas');
    mkdirSync(dir, { recursive: true });
    writeFileSync(path.join(dir, 'accounts.schema.json'), JSON.stringify(SCHEMA('accounts')));
    expect(await cli(rt, ['sdk', 'types', '--schemas', 'schemas', '--out', 'types.ts'])).toBe(0);
    expect(readFileSync(path.join(rt.process.cwd(), 'types.ts'), 'utf-8')).toContain('accounts');
    expect(rt.requests).toEqual([]);
  });

  it('temp file and rename', async () => {
    const { rt, cwd } = await sdkWorld();
    const file = path.join(cwd, 'kn-types.ts');
    writeFileSync(file, '// old\n');
    const inode = statSync(file).ino;
    expect(await cli(rt, ['sdk', 'types'])).toBe(0);
    expect(statSync(file).ino).not.toBe(inode);
    expect(readdirSync(cwd).filter((name) => name.endsWith('.tmp'))).toEqual([]);
  });
});
