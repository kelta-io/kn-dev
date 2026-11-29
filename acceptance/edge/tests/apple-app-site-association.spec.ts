/**
 * P8.02 — the association file (spec: kn-dev/specs/p8/02-renderer-apple.md, R51, C5).
 *
 * kn-edge serves `/.well-known/apple-app-site-association` on the root base from the platform
 * setting `native.apple.app-ids`: `404` while it is empty, else the ids as universal links on
 * every path and as web credentials, with no sign-in and cached for an hour. Each case writes the
 * platform value, so it needs PLATFORM_BASE_URL, PLATFORM_TOKEN and ALLOW_MUTATION=1, and puts back
 * what was there. Environment: see ../support/edge.ts.
 */
import { test, expect, type APIRequestContext } from '@playwright/test';
import {
  ALLOW_MUTATION,
  edgeRoot,
  eventually,
  expectEdgeError,
  need,
  platform,
  restoreSettingValue,
  send,
  show,
  writeSettingValue,
} from '../support/edge';
import { forSlice } from '../support/slices';

const PATH = '/.well-known/apple-app-site-association';
const KEY = 'native.apple.app-ids';

/** Sets the app ids, runs `check` once the edge answers with them, then puts back the old value. */
async function withAppIds(request: APIRequestContext, ids: string[], check: () => Promise<void>): Promise<void> {
  const operator = need(platform, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN: a platform admin');
  test.skip(!ALLOW_MUTATION, 'writes a platform setting every tenant sees; set ALLOW_MUTATION=1 on a throwaway stack');
  const written = await writeSettingValue(request, operator, KEY, 'platform', ids);
  try {
    await eventually('the association file follows the setting', async () => {
      const reply = await send(request, edgeRoot, 'GET', PATH);
      if (ids.length === 0) return reply.status === 404;
      return reply.status === 200 && JSON.stringify(reply.body.webcredentials) === JSON.stringify({ apps: ids });
    });
    await check();
  } finally {
    await restoreSettingValue(request, operator, written);
  }
}

test.describe('P8.02 apple-app-site-association', forSlice('p8/02'), () => {
  test('answers 404 with no app ids', async ({ request }) => {
    await withAppIds(request, [], async () => {
      const reply = await send(request, edgeRoot, 'GET', PATH);
      expectEdgeError(reply, 404, 'NOT_FOUND');
    });
  });

  test('serves the app ids from native.apple.app-ids without sign-in', async ({ request }) => {
    const ids = ['ABCDE12345.test.kn-apple.acceptance', 'ABCDE12345.test.kn-apple.beta'];
    await withAppIds(request, ids, async () => {
      // `edgeRoot` sends no credential.
      const reply = await send(request, edgeRoot, 'GET', PATH);
      expect(reply.status, show(reply)).toBe(200);
      expect(reply.headers['content-type'] ?? '').toMatch(/^application\/json/);
      expect(reply.body, show(reply)).toEqual({
        applinks: { details: [{ appIDs: ids, components: [{ '/': '/*' }] }] },
        webcredentials: { apps: ids },
      });
      const head = await send(request, edgeRoot, 'HEAD', PATH);
      expect(head.status, show(head)).toBe(200);
      expect(head.text).toBe('');
    });
  });

  test('is cached for an hour', async ({ request }) => {
    await withAppIds(request, ['ABCDE12345.test.kn-apple.acceptance'], async () => {
      const reply = await send(request, edgeRoot, 'GET', PATH);
      expect(reply.status, show(reply)).toBe(200);
      expect(reply.headers['cache-control'], show(reply)).toBe('public, max-age=3600');
    });
  });
});
