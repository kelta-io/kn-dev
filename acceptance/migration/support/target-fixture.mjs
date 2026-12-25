// Verify both target-stage harnesses can only reach the exact disposable official fixture.
import assert from 'node:assert/strict';
import { execFileSync } from 'node:child_process';
import { readFileSync } from 'node:fs';
import { join } from 'node:path';
import { createHash } from 'node:crypto';

export function assertOfficialTargetFixture() {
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
}
