import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { bodyOf, clear, sent, world } from '../../testing/world.ts';

describe('writes (kn-dev spec p5/21 C12, R4, R5)', () => {
  it('create posts, update patches only the given fields', async () => {
    const { rt, fake } = await world();
    expect(
      await cli(rt, ['records', 'create', 'accounts', '--set', 'name=A', '--set', 'amount=1', '--set', 'done=false']),
    ).toBe(0);
    const id = fake.records.get('accounts')?.[0]?.id as string;
    expect(rt.captured.out).toBe(`created accounts ${id}\n`);
    expect(await cli(rt, ['records', 'update', 'accounts', id, '--set', 'done=true', '--output', 'json'])).toBe(0);
    const body = bodyOf(rt, 'PATCH', `/api/accounts/${id}`) as { data: Record<string, unknown> };
    expect(body.data).toEqual({ type: 'accounts', id, attributes: { done: true } });
    expect(fake.records.get('accounts')?.[0]?.attributes).toEqual({ name: 'A', amount: 1, done: true });
    expect(await cli(rt, ['records', 'update', 'accounts', id])).toBe(2);
  });

  it('--if-match sends If-Match and STALE_WRITE is exit 5', async () => {
    const { rt, fake } = await world();
    const record = fake.put('accounts', { name: 'A' });
    expect(await cli(rt, ['records', 'update', 'accounts', record.id, '--set', 'name=B', '--if-match', '"1"'])).toBe(0);
    expect(rt.requests.find((r) => r.method === 'PATCH')?.headers['if-match']).toBe('"1"');
    expect(await cli(rt, ['records', 'update', 'accounts', record.id, '--set', 'name=C', '--if-match', '"1"'])).toBe(5);
    expect(rt.captured.err).toContain('STALE_WRITE');
  });

  it('delete asks, --yes skips, no terminal refuses', async () => {
    const { rt, fake } = await world();
    const record = fake.put('accounts', { name: 'A' });
    expect(await cli(rt, ['records', 'delete', 'accounts', record.id])).toBe(2);
    expect(rt.captured.err).toContain('CONFIRMATION_REQUIRED');
    expect(rt.requests).toEqual([]);
    rt.tty.stdin = true;
    rt.tty.stderr = true;
    rt.confirmAnswer = false;
    expect(await cli(rt, ['records', 'delete', 'accounts', record.id])).toBe(2);
    expect(rt.requests).toEqual([]);
    rt.confirmAnswer = true;
    expect(await cli(rt, ['records', 'delete', 'accounts', record.id])).toBe(0);
    expect(fake.records.get('accounts')).toHaveLength(0);
    rt.tty.stdin = false;
    const other = fake.put('accounts', { name: 'B' });
    clear(rt);
    expect(await cli(rt, ['records', 'delete', 'accounts', other.id, '--yes'])).toBe(0);
    expect(rt.captured.out).toBe(`deleted accounts ${other.id}\n`);
    expect(sent(rt).at(-1)).toBe(`DELETE /api/accounts/${other.id}`);
  });

  it("a read-only collection gets the server's 403", async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'create', 'locked', '--set', 'label=x', '--output', 'json'])).toBe(1);
    expect(rt.captured.err).toContain('READ_ONLY_COLLECTION');
    expect(sent(rt).some((r) => r.startsWith('POST /api/locked'))).toBe(true);
  });

  it('a config collection write notes kelta config <type> apply', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'create', 'global-picklists', '--set', 'name=p'])).toBe(0);
    expect(rt.captured.err).toContain('kelta config global-picklists apply');
  });

  it('get reads one record with include and fields', async () => {
    const { rt, fake } = await world();
    const record = fake.put('accounts', { name: 'A', amount: 3 });
    expect(await cli(rt, ['records', 'get', 'accounts', record.id, '--fields', 'name', '--include', 'owner'])).toBe(0);
    expect(rt.captured.out).toBe(`id\t${record.id}\nname\tA\namount\t3\n`);
    const q = new URLSearchParams(sent(rt).at(-1)?.split('?')[1]);
    expect(q.get('fields[accounts]')).toBe('name');
    expect(q.get('include')).toBe('owner');
  });
});
