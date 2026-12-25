// Replays the exact legacy source, exports an authenticated artifact, independently computes
// the approval digest and runs the target importer in an isolated official KN test database.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash, randomBytes } from 'node:crypto';
import { SourceFixture, SELECTED_TENANT } from './source-fixture.mjs';
import { independentFrames } from './artifact.mjs';

const converter = process.env.KN_MIGRATION_CONVERTER;
const reference = process.env.KN_MIGRATION_REFERENCE_REPO;
const targetTest = process.env.KN_MIGRATION_TARGET_TEST_BINARY;
assert.ok(converter && existsSync(converter));
assert.ok(reference && existsSync(reference));
assert.ok(targetTest && existsSync(targetTest));
const targetDatabase = new URL(process.env.DATABASE_URL);
// Confirm this endpoint belongs to the exact official, disposable test-db.sh cluster.
const fixtureKey = process.env.KN_TEST_DB_KEY;
assert.ok(fixtureKey, 'explicit isolated KN_TEST_DB_KEY required');
const stateName = 'kn-test-db.' + createHash('sha256').update(fixtureKey).digest('hex').slice(0, 16) + '.id';
const cluster = readFileSync(join(process.env.XDG_RUNTIME_DIR || '/tmp', stateName), 'utf8').trim();
assert.match(cluster, /^kn-ci-[0-9a-f]{12}$/);
const ports = execFileSync('docker', ['port', cluster + '-pg', '5432/tcp'], { encoding: 'utf8' }).trim().split('\n');
assert.ok(ports.includes(targetDatabase.host), 'target endpoint must match the isolated test fixture container');
assert.equal(targetDatabase.pathname, '/kn_test');
assert.equal(targetDatabase.username, 'postgres');

const work = mkdtempSync(join(tmpdir(), 'kn-phase7-target-rehearsal-'));
const fixture = new SourceFixture(reference, process.env.KN_MIGRATION_FIXTURE_POSTGRES_IMAGE);
try {
  await fixture.start();
  fixture.readerCannotWrite();
  const before = fixture.fingerprints();
  const artifact = join(work, 'fixture.knm');
  const key = join(work, 'key');
  const keyBytes = randomBytes(32);
  writeFileSync(key, keyBytes, { mode: 0o600, flag: 'wx' });
  const exported = fixture.invoke(converter, 'export', { artifact, artifactKeyFile: key });
  const report = JSON.parse(exported.stdout);
  assert.notEqual(exported.status, 0);
  assert.equal(report.migrationReady, false);
  assert.ok(report.blockers.some(({ code }) => code === 'PARTIAL_SYNTHETIC_EXPORT'));
  const frames = independentFrames(readFileSync(artifact), keyBytes);
  const digest = createHash('sha256');
  for (const frame of [frames[0], frames.at(-1)]) {
    const length = Buffer.alloc(8);
    length.writeBigUInt64BE(BigInt(frame.encoded.length));
    digest.update(length).update(frame.encoded);
  }
  const targetId = (dataset) => {
    const matching = frames.filter((frame) => frame.type === 'record' && frame.data.dataset === dataset);
    assert.equal(matching.length, 1);
    return matching[0].data.targetId;
  };
  const expected = {
    runId: frames[0].data.runId,
    tenantId: targetId('public.tenant'),
    collectionId: targetId('public.collection'),
    fieldId: targetId('public.field'),
    recordId: targetId('physical.collection-1'),
  };
  assert.equal(frames[0].data.tenantSlug, SELECTED_TENANT);
  const result = spawnSync(targetTest, [
    '--exact', 'tenancy::it::phase7_migration_artifact_to_target', '--include-ignored',
  ], {
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
    env: {
      ...process.env,
      KN_MIGRATION_SYNTHETIC_ARTIFACT: artifact,
      KN_MIGRATION_SYNTHETIC_KEY: key,
      KN_MIGRATION_SYNTHETIC_COMMITMENT: digest.digest('hex'),
      KN_MIGRATION_SYNTHETIC_EXPECTED: JSON.stringify(expected),
    },
  });
  assert.equal(result.status, 0, 'real target fixture must accept and verify the exact artifact projection: ' + result.stderr + result.stdout);
  assert.match(result.stdout, /test result: ok\. 1 passed; 0 failed/, 'target rehearsal must execute exactly one test');
  process.stdout.write(result.stdout);
  assert.deepEqual(fixture.fingerprints(), before, 'source fixture databases must remain unchanged');
  keyBytes.fill(0);
} finally {
  fixture.stop();
  rmSync(work, { recursive: true, force: true });
}
