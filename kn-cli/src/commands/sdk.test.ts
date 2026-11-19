import { mkdirSync, readFileSync, writeFileSync } from 'node:fs';
import path from 'node:path';

import { describe, expect, it } from 'vitest';

import { fakeRuntime, jsonApi, SLUG } from '../testing/fakes.ts';
import { errorCode, SCHEMA, sdkWorld } from '../testing/sdk.ts';
import { cli } from '../testing/seed.ts';

describe('kelta sdk types (kn-dev spec p5/22 C15)', () => {
  it('schemasFromApi through the session', async () => {
    const { rt, cwd } = await sdkWorld();
    expect(await cli(rt, ['sdk', 'types', '--output', 'json'])).toBe(0);
    const file = path.join(cwd, 'kn-types.ts');
    const data = JSON.parse(rt.captured.out);
    expect(data).toMatchObject({ file, changed: true });
    expect(data.collections.map((c: { name: string }) => c.name)).toEqual(['accounts', 'contacts']);
    const types = readFileSync(file, 'utf-8');
    expect(types).toContain('accounts');
    expect(types).toContain('contacts');
    expect(rt.requests.map((r) => new URL(r.url).pathname)).toEqual([
      `/${SLUG}/api/collection-definitions`,
      `/${SLUG}/api/collection-definitions`,
    ]);
    expect(rt.requests[0]?.headers.authorization).toMatch(/^Bearer /);
    expect(new URL(rt.requests[0]?.url ?? '').searchParams.get('fields[collection-definitions]')).toBe(
      'name,schema,schemaHash',
    );
    rt.captured.out = '';
    expect(await cli(rt, ['sdk', 'types'])).toBe(0);
    expect(rt.captured.out).toBe(`${file} is up to date\n`);
  });

  it('--out resolves against the working directory', async () => {
    const { rt, cwd } = await sdkWorld();
    mkdirSync(path.join(cwd, 'src'), { recursive: true });
    expect(await cli(rt, ['sdk', 'types', '--out', 'src/types.ts'])).toBe(0);
    expect(rt.captured.out).toBe(`wrote 2 collections to ${path.join(cwd, 'src', 'types.ts')}\n`);
  });

  it('without a session exits 3', async () => {
    const rt = fakeRuntime();
    expect(await cli(rt, ['sdk', 'types'])).toBe(3);
    expect(rt.requests).toEqual([]);
  });

  it('the platform refusal passes through', async () => {
    const { rt, platform } = await sdkWorld();
    for (const family of platform.families.values()) family.live = false;
    expect(await cli(rt, ['sdk', 'types'])).toBe(3);
    expect(errorCode(rt)).toBe('SESSION_ENDED');
  });

  it('a page link off the tenant API is refused', async () => {
    const { rt, platform } = await sdkWorld();
    const inner = platform.extra;
    platform.extra = async (request) => {
      const answer = await (inner as NonNullable<typeof inner>)(request);
      if (answer.status === 599) return answer;
      const body = (await answer.json()) as { links: Record<string, string> };
      body.links = { next: 'https://elsewhere.example/api/collection-definitions' };
      return jsonApi(body);
    };
    expect(await cli(rt, ['sdk', 'types'])).toBe(1);
    expect(errorCode(rt)).toBe('NEXT_LINK_REFUSED');
    expect(rt.requests).toHaveLength(1);
  });

  it('a stale file stays as it was until written', async () => {
    const { rt, cwd, schemas } = await sdkWorld();
    const file = path.join(cwd, 'kn-types.ts');
    writeFileSync(file, '// old\n');
    expect(await cli(rt, ['sdk', 'types', '--check'])).toBe(1);
    expect(errorCode(rt)).toBe('TYPES_STALE');
    expect(readFileSync(file, 'utf-8')).toBe('// old\n');
    expect(await cli(rt, ['sdk', 'types'])).toBe(0);
    expect(await cli(rt, ['sdk', 'types', '--check'])).toBe(0);
    schemas.set('accounts', SCHEMA('accounts', { phone: { type: 'string' } }));
    expect(await cli(rt, ['sdk', 'types', '--check'])).toBe(1);
  });
});
