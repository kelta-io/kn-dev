import { describe, expect, it } from 'vitest';

import { jsonApi } from '../testing/fakes.ts';
import { cli } from '../testing/seed.ts';
import { world } from '../testing/world.ts';

describe('the server decides (kn-dev spec p5/21 C2, C34, R22)', () => {
  it('server errors pass through with their exit code', async () => {
    for (const [status, exit] of [
      [401, 3],
      [403, 1],
      [404, 4],
      [409, 5],
      [429, 5],
      [400, 1],
    ] as const) {
      const { rt, fake } = await world();
      const object = {
        status: String(status),
        code: `CODE_${status}`,
        detail: 'Platform admin required',
        source: { pointer: '/x' },
      };
      fake.answers.set('GET /api/admin/tenants', () => jsonApi({ errors: [object] }, status));
      expect(await cli(rt, ['tenants', 'list', '--output', 'json']), String(status)).toBe(exit);
      expect(JSON.parse(rt.captured.err)).toEqual({ errors: [object] });
      expect(rt.captured.out).toBe('');
    }
  });

  it('a 401 on a write is not resent after the one refresh', async () => {
    const { rt, fake, platform } = await world();
    let posts = 0;
    fake.answers.set('POST /api/accounts', () => {
      posts += 1;
      return jsonApi({ errors: [{ status: '401', code: 'UNAUTHENTICATED' }] }, 401);
    });
    expect(await cli(rt, ['records', 'create', 'accounts', '--set', 'name=A'])).toBe(3);
    expect(posts).toBe(2);
    expect(platform.refreshCount).toBe(1);
  });
});
