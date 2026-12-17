/** P10.06 R14/R30: the installed version can change while an older run keeps its engine. */
import { readFileSync } from 'node:fs';
import { randomUUID } from 'node:crypto';
import { admin, call, create, resourceOf, show, until, whileBusy } from '../support/api';
import { planAndApply } from '../support/installs';
import { sha256Hex } from '../support/module-fixture.mjs';
import { forSlice } from '../support/slices';
import { expect, test } from '../support/test';
import { fetchVersion, installsOf } from '../support/wasm';

test('VERIFY can reopen the recorded component after upgrading the calculator', forSlice('p10/06'), async ({ request, moduleFixture }) => {
  const kind = process.env.CALC_ACCEPTANCE_KIND;
  const subject = process.env.CALC_ACCEPTANCE_SUBJECT;
  const moduleId = process.env.CALC_ACCEPTANCE_MODULE_ID;
  const component = process.env.CALC_ACCEPTANCE_COMPONENT_PATH;
  test.skip(!kind || !subject || !moduleId || !component, 'needs the disposable calculation upgrade fixture');
  test.setTimeout(120_000);
  const runs = '/api/calculation-runs';
  async function calculate(verifies?: string) {
    const start = await whileBusy(() => create(request, admin, runs, 'calculation-runs', {
      kind, key: randomUUID(),
      ...(verifies ? { mode: 'VERIFY' } : { subjects: { ids: [subject] } }),
    }, verifies ? { verifies: { data: { type: 'calculation-runs', id: verifies } } } : undefined));
    expect(start.status, show(start)).toBe(201);
    const id = resourceOf(start).id;
    const final = await until(
      () => call(request, admin, 'GET', `${runs}/${id}`),
      (reply) => reply.status === 200 && ['CALCULATED', 'FAILED', 'CANCELLED'].includes(String(resourceOf(reply).attributes.status)),
      45_000,
    );
    expect(final.status, show(final)).toBe(200);
    expect(resourceOf(final).attributes.status, show(final)).toBe('CALCULATED');
    return resourceOf(final);
  }

  const original = await calculate();
  const engine = original.attributes.engine as { digest: string; moduleVersion: string };
  expect(engine.moduleVersion).toBe('1.0.0');
  const [install] = await installsOf(request, admin, moduleId!);
  expect(install).toMatchObject({ id: expect.any(String) });
  const installId = (install as { id: string }).id;

  const files = moduleFixture.space('calculator-upgrade');
  // A custom section gives the same calculator a different component digest.
  const bytes = Buffer.concat([readFileSync(component!), Buffer.from([0, 3, 1, 120, 1])]);
  files.serve('code.wasm', { body: bytes });
  const contents = JSON.stringify({ formatVersion: 1, files: [{
    path: 'package.json', content: JSON.stringify({ formatVersion: 1, id: moduleId, settingNamespaces: [] }),
  }] });
  files.serve('kn-package.json', { body: contents });
  const url = files.serve('kn-module.json', { body: JSON.stringify({
    protocolVersion: 2, id: moduleId, version: '2.0.0', name: 'Calculator probe', description: 'Acceptance fixture',
    tier: 'tenant', package: { path: 'kn-package.json', sha256: sha256Hex(contents) },
    wasmComponents: [{ key: 'code', path: 'code.wasm', sha256: sha256Hex(bytes), world: 'kn:extension/calculation@1.0.0' }],
    calculators: [{ key: 'statement', runtime: 'wasm', wasm: { component: 'code' } }],
  }) });
  const stored = await whileBusy(() => fetchVersion(request, admin, url));
  expect(stored.status, show(stored)).toBe(201);
  await planAndApply(request, admin, { operation: 'upgrade', installId, versionId: resourceOf(stored).id });

  const following = await calculate();
  expect(following.attributes.engine).toMatchObject({ digest: sha256Hex(bytes), moduleVersion: '2.0.0' });
  expect(sha256Hex(bytes)).not.toBe(engine.digest);
  const replay = await calculate(original.id);
  expect(replay.attributes.engine).toEqual(engine);
  expect(replay.attributes).toMatchObject({ subjectsMatched: 1, resultRecords: 0 });
});
