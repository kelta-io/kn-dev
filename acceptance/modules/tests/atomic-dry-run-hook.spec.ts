/** P10.02 R15/Q4: an installed hook distinguishes a preview from a committed atomic write. */
import { readFileSync } from 'node:fs';
import { admin, until } from '../support/api';
import { registerSecret } from '../support/run-secrets';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';
import { dropScratch, fetchAndInstall, recordsNamed, scratchCollection, serveStubModule, uninstall, type Install } from '../support/wasm';

const jsProbe = Buffer.from(`
  export function beforeSave(write) {
    return { change: { note: write.dryRun === true ? 'preview' : 'committed' } };
  }
  export function beforeDelete() { return { allow: true }; }
  export function validate() { return []; }
`);

for (const language of ['WASM', 'JavaScript']) {
  test(`an installed ${language} hook sees dryRun without persisting the preview`, forSlice('p10/02'), async ({ request, moduleFixture }) => {
    test.setTimeout(180_000);
    const scratch = await scratchCollection(request, admin);
    let install: Install | null = null;
    try {
      const javascript = language === 'JavaScript';
      const bytes = javascript ? jsProbe : readFileSync(new URL('../../../kn-core/crates/core-wasm/tests/probe.wasm', import.meta.url));
      const module = serveStubModule(moduleFixture.space('atomic-dry-run'), {
        collection: scratch.name,
        javascript,
        probe: { bytes, hook: 'dry-run' },
      });
      install = await fetchAndInstall(request, admin, module);
      const operations = {
        'atomic:operations': [{ op: 'add', data: { type: scratch.name, attributes: { name: 'atomic-preview' } } }],
      };
      const authorization = `Bearer ${registerSecret(admin.token ?? '')}`;
      const endpoint = `${admin.base}/api/operations`;
      const mediaType = 'application/vnd.api+json; ext="https://jsonapi.org/ext/atomic"';
      const post = (url: string) => request.post(url, {
        data: operations,
        headers: { Authorization: authorization, 'Content-Type': mediaType, Accept: mediaType },
      });
      const settled = (url: string) => until(
        () => post(url),
        (reply) => reply.status() !== 503 || reply.headers()['retry-after'] === undefined,
        30_000,
      );
      const preview = await settled(`${endpoint}?dryRun=true`);
      expect(preview.status(), await preview.text()).toBe(200);
      expect(await preview.json()).toMatchObject({
        'atomic:results': [{ data: { attributes: { note: 'preview' } } }],
        meta: { dryRun: true },
      });
      expect(await recordsNamed(request, admin, scratch.name, 'atomic-preview')).toHaveLength(0);

      const committed = await settled(endpoint);
      expect(committed.status(), await committed.text()).toBe(200);
      expect(await committed.json()).toMatchObject({
        'atomic:results': [{ data: { attributes: { note: 'committed' } } }],
      });
      expect(await recordsNamed(request, admin, scratch.name, 'atomic-preview')).toEqual([
        expect.objectContaining({ attributes: expect.objectContaining({ note: 'committed' }) }),
      ]);
    } finally {
      await uninstall(request, admin, install);
      await dropScratch(request, admin, scratch);
    }
  });
}
