/**
 * P8.44e: a flow that comes in a module package (spec specs/p8/44-data-safety.md, R32, R33). It
 * never names the user it runs as, and the admin sees it before consenting. Status: written with the
 * spec, not yet run.
 *
 * Each case publishes its own module. Nothing is installed in the first two; the third removes its install.
 */
import type { APIRequestContext } from '@playwright/test';

import { expect, test } from '../support/test';
import { admin, show } from '../support/api';
import {
  ACKNOWLEDGE,
  applyOf,
  awaitInstall,
  blockersOf,
  digestOf,
  dropVersionQuietly,
  installVersion,
  noticesSettled,
  planOf,
  publishWithBaseUrl,
  section,
  storeVersion,
  uninstallQuietly,
} from '../support/installs';
import type { ModuleFixture } from '../support/module-fixture.mjs';
import { moduleId, type Json, type TreeFile } from '../support/modules';
import { forSlice } from '../support/slices';

/** A flow that starts when an account changes and does nothing. */
function flow(name: string, extra: Json = {}): Json {
  return {
    name,
    displayName: `Acc ${name}`,
    description: 'A packaged flow of an acceptance module.',
    active: false,
    trigger: { type: 'record', config: { collection: 'users', changeTypes: ['UPDATED'] } },
    definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } },
    ...extra,
  };
}

const flowsFile = (rows: readonly Json[]): TreeFile => ({
  path: 'records/flows.json',
  content: `${JSON.stringify({ collection: 'flows', records: rows }, null, 2)}\n`,
});

test.describe('P8.44e packaged flows', forSlice('p8/44e'), () => {
  const versions: string[] = [];
  const installs: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of installs.splice(0)) await uninstallQuietly(request, admin, id);
    for (const id of versions.splice(0).reverse()) await dropVersionQuietly(request, admin, id);
  });

  /** Publishes version `version` of module `id` with `rows` as its flows; the stored version's id. */
  async function publish(request: APIRequestContext, fixture: ModuleFixture, id: string, version: string, rows: readonly Json[]): Promise<string> {
    const base = fixture.space(`p844-${id}-${version}`);
    base.serve('lifecycle', ACKNOWLEDGE);
    const published = publishWithBaseUrl(fixture, base, { id, version, packageFiles: [flowsFile(rows)] });
    const stored = await storeVersion(request, admin, published);
    versions.push(stored);
    return stored;
  }

  test('a packaged flow that names a user is a blocker', async ({ request, moduleFixture }) => {
    const id = moduleId();
    const name = `${id}-nightly`;
    const versionId = await publish(request, moduleFixture, id, '1.0.0', [flow(name, { runAs: 'someone@example.com' })]);
    const plan = await planOf(request, admin, { operation: 'install', versionId });
    expect(blockersOf(plan).map((finding) => finding.code), show(plan)).toContain('PACKAGE_FLOW_RUN_AS');
  });

  test('the consent lists a packaged flow', async ({ request, moduleFixture }) => {
    const id = moduleId();
    const name = `${id}-on-user`;
    const versionId = await publish(request, moduleFixture, id, '1.0.0', [flow(name)]);
    const plan = await planOf(request, admin, { operation: 'install', versionId });
    expect(blockersOf(plan), show(plan)).toEqual([]);
    expect(section(plan, 'consent').flows).toEqual([
      expect.objectContaining({ name, trigger: 'record', source: 'users', tools: [], active: false, actsAs: 'the person who caused it' }),
    ]);
  });

  test('an upgrade that adds a flow needs consent again', async ({ request, moduleFixture }) => {
    const id = moduleId();
    const first = await publish(request, moduleFixture, id, '1.0.0', [flow(`${id}-first`)]);
    const installId = await installVersion(request, admin, first);
    installs.push(installId);
    await awaitInstall(request, admin, installId, (a) => a.status === 'active' && noticesSettled(a));

    const added = `${id}-second`;
    const versionId = await publish(request, moduleFixture, id, '1.1.0', [flow(`${id}-first`), flow(added)]);
    const upgrading = { operation: 'upgrade', installId, versionId } as const;
    const plan = await planOf(request, admin, upgrading);
    expect(JSON.stringify(section(plan, 'consent').widened)).toContain(added);
    const applied = await applyOf(request, admin, upgrading, digestOf(plan));
    expect(applied.status, show(applied)).toBe(201);
  });
});
