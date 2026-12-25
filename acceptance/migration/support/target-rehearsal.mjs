// Replays the exact legacy source, exports an authenticated artifact, independently computes
// the approval digest and runs the target importer in an isolated official KN test database.
import assert from 'node:assert/strict';
import { execFileSync, spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash, randomBytes } from 'node:crypto';
import { SourceFixture, SELECTED_TENANT, SELECTED_ID } from './source-fixture.mjs';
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
  fixture.populateTypedRecords();
  const before = fixture.fingerprints();
  const artifact = join(work, 'fixture.knm');
  const key = join(work, 'key');
  const keyBytes = randomBytes(32);
  writeFileSync(key, keyBytes, { mode: 0o600, flag: 'wx' });
  function exportArtifact(path) {
    const beforeExport = fixture.fingerprints();
    const exported = fixture.invoke(converter, 'export', { artifact: path, artifactKeyFile: key });
    const report = JSON.parse(exported.stdout);
    assert.notEqual(exported.status, 0);
    assert.equal(report.migrationReady, false);
    assert.ok(report.blockers.some(({ code }) => code === 'PARTIAL_SYNTHETIC_EXPORT'));
    const frames = independentFrames(readFileSync(path), keyBytes);
    const digest = createHash('sha256');
    for (const frame of [frames[0], frames.at(-1)]) {
      const length = Buffer.alloc(8);
      length.writeBigUInt64BE(BigInt(frame.encoded.length));
      digest.update(length).update(frame.encoded);
    }
    assert.deepEqual(fixture.fingerprints(), beforeExport);
    return { frames, commitment: digest.digest('hex') };
  }
  function runTarget(name, path, commitment, expected = {}) {
    const result = spawnSync(targetTest, ['--exact', 'tenancy::it::' + name, '--include-ignored'], {
      encoding: 'utf8',
      stdio: ['ignore', 'pipe', 'pipe'],
      env: {
        ...process.env,
        KN_MIGRATION_SYNTHETIC_ARTIFACT: path,
        KN_MIGRATION_SYNTHETIC_KEY: key,
        KN_MIGRATION_SYNTHETIC_COMMITMENT: commitment,
        KN_MIGRATION_SYNTHETIC_EXPECTED: JSON.stringify(expected),
      },
    });
    assert.equal(result.status, 0, 'synthetic target rehearsal failed: ' + result.stderr + result.stdout);
    assert.match(result.stdout, /test result: ok\. 1 passed; 0 failed/, 'target rehearsal must execute exactly one test');
    process.stdout.write(result.stdout);
  }
  const { frames, commitment } = exportArtifact(artifact);
  const targetId = (dataset) => {
    const matching = frames.filter((frame) => frame.type === 'record' && frame.data.dataset === dataset);
    assert.equal(matching.length, 1);
    return matching[0].data.targetId;
  };
  const sourceActorDigest = (actor) => {
    if (actor === null) return null;
    const digest = createHash('sha256');
    for (const part of ['public.platform_user', actor]) {
      const encoded = Buffer.from(part);
      const length = Buffer.alloc(8);
      length.writeBigUInt64BE(BigInt(encoded.length));
      digest.update(length).update(encoded);
    }
    return [...digest.digest()];
  };
  const expected = {
    runId: frames[0].data.runId,
    tenantId: targetId('public.tenant'),
    collectionId: targetId('public.collection'),
    fieldIds: Object.fromEntries(frames.filter((frame) => frame.type === 'record' && frame.data.dataset === 'public.field')
      .map(({ data }) => [JSON.parse(data.rowJson).name, data.targetId])),
    recordIds: Object.fromEntries(frames.filter((frame) => frame.type === 'record' && frame.data.dataset === 'physical.collection-1')
      .map(({ data }) => [JSON.parse(data.rowJson).label, data.targetId])),
    actorDigests: Object.fromEntries(frames.filter((frame) => frame.type === 'record' && frame.data.dataset === 'physical.collection-1')
      .map(({ data }) => {
        const row = JSON.parse(data.rowJson);
        return [row.label, { createdBy: sourceActorDigest(row.created_by), updatedBy: sourceActorDigest(row.updated_by) }];
      })),
  };
  assert.equal(frames[0].data.tenantSlug, SELECTED_TENANT);
  runTarget('phase7_migration_artifact_to_target', artifact, commitment, expected);
  assert.deepEqual(fixture.fingerprints(), before, 'source fixture databases must remain unchanged');

  // Both cases are valid encrypted artifacts from the same source contract. The typed
  // mapper must refuse the unsupported feature or dangling reference before target writes.
  for (const [name, mutation, restore] of [
    ['dangling-lookup',
      "UPDATE \"migration-alpha\".fixture_records SET parent_record='a9990000-0000-4000-8000-000000000001' WHERE label='alpha';",
      "UPDATE \"migration-alpha\".fixture_records SET parent_record='a1000000-0000-4000-8000-000000000007' WHERE label='alpha';"],
    ['missing-required-value',
      "UPDATE \"migration-alpha\".fixture_records SET label=NULL WHERE id='a1000000-0000-4000-8000-000000000006';",
      "UPDATE \"migration-alpha\".fixture_records SET label='alpha' WHERE id='a1000000-0000-4000-8000-000000000006';"],
    ['immutable-field',
      `UPDATE field SET immutable=true WHERE tenant_id='${SELECTED_ID}' AND name='wide_number';`,
      `UPDATE field SET immutable=false WHERE tenant_id='${SELECTED_ID}' AND name='wide_number';`],
  ]) {
    fixture.source.execute(mutation);
    const mutatedState = fixture.fingerprints();
    try {
      const badArtifact = join(work, name + '.knm');
      const bad = exportArtifact(badArtifact);
      runTarget('phase7_migration_rejects_physical_artifact', badArtifact, bad.commitment);
      assert.deepEqual(fixture.fingerprints(), mutatedState, 'converter and target rejection may not change source contents');
    } finally {
      fixture.source.execute(restore);
    }
  }
  // The fixture's own deliberate metadata updates can advance its audit timestamps. The
  // per-invocation fingerprints above prove the converter itself has not changed anything.
  keyBytes.fill(0);
} finally {
  fixture.stop();
  rmSync(work, { recursive: true, force: true });
}
