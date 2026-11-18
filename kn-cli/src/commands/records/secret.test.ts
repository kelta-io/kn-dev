import { describe, expect, it } from 'vitest';

import { cli } from '../../testing/seed.ts';
import { bodyOf, sent, world } from '../../testing/world.ts';

const CANARY = 'sk_live_CANARYVALUE123';

describe('a secret never goes on the command line (kn-dev spec p5/21 C11)', () => {
  it('a writeOnly or secret field refuses --set', async () => {
    const { rt } = await world();
    expect(await cli(rt, ['records', 'create', 'accounts', '--set', `apiKey=${CANARY}`, '--output', 'json'])).toBe(2);
    expect(rt.captured.err).toContain('SECRET_ON_COMMAND_LINE');
    expect(sent(rt).some((r) => r.startsWith('POST'))).toBe(false);
    expect(rt.captured.err).not.toContain(CANARY);
  });

  it('--set-stdin reads one line without echo', async () => {
    const { rt } = await world();
    rt.stdin = `${CANARY}\nsecond line\n`;
    expect(await cli(rt, ['records', 'create', 'accounts', '--set', 'name=A', '--set-stdin', 'apiKey'])).toBe(0);
    expect((bodyOf(rt, 'POST', '/api/accounts') as { data: { attributes: unknown } }).data.attributes).toEqual({
      name: 'A',
      apiKey: CANARY,
    });
  });

  it('the value is in no output, verbose line or error', async () => {
    const { rt } = await world();
    rt.stdin = `${CANARY}\n`;
    await cli(rt, ['records', 'create', 'accounts', '--set-stdin', 'apiKey', '--verbose', '--output', 'json']);
    rt.stdin = `${CANARY}\n`;
    await cli(rt, ['records', 'create', 'accounts', '--set-stdin', 'apiKey', '--set', 'amount=x', '--verbose']);
    await cli(rt, ['records', 'create', 'accounts', '--set', `apiKey=${CANARY}`, '--verbose']);
    expect(rt.captured.err).not.toContain(CANARY);
    expect(rt.captured.out).not.toContain(CANARY);
  });
});
