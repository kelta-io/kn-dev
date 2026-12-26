// A separate synthetic identity-stage rehearsal using the tagged source, authenticated
// artifact, actual KN converter and the migrated isolated test database.
import assert from 'node:assert/strict';
import { spawnSync } from 'node:child_process';
import { existsSync, mkdtempSync, writeFileSync, readFileSync, rmSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash, randomBytes } from 'node:crypto';
import { SourceFixture, SELECTED_ID, SELECTED_TENANT } from './source-fixture.mjs';
import { independentFrames } from './artifact.mjs';
import { assertOfficialTargetFixture } from './target-fixture.mjs';

const converter = process.env.KN_MIGRATION_CONVERTER;
const reference = process.env.KN_MIGRATION_REFERENCE_REPO;
const targetTest = process.env.KN_MIGRATION_TARGET_TEST_BINARY;
for (const [label, value] of Object.entries({ converter, reference, targetTest })) {
  assert.ok(value && existsSync(value), 'missing local synthetic test input: ' + label);
}
assertOfficialTargetFixture();
const fixture = new SourceFixture(reference, process.env.KN_MIGRATION_FIXTURE_POSTGRES_IMAGE);
const work = mkdtempSync(join(tmpdir(), 'kn-migration-target-identity-'));
const key = join(work, 'artifact-key');
const keyBytes = randomBytes(32);
writeFileSync(key, keyBytes, { mode: 0o600, flag: 'wx' });

// Known synthetic-only test credentials. Never use an existing person's password, token,
// digest or source identity. These fixed values are public fixtures, not secrets.
const user = 'a1000000-0000-4000-8000-000000000002';
const profile = 'a1000000-0000-4000-8000-000000000003';
const manager = 'a1000000-0000-4000-8000-000000000081';
const live = 'a1000000-0000-4000-8000-000000000082';
const raw = 'klt_test012345678901234567890123456789012345';
const sha = (value) => createHash('sha256').update(value).digest('hex');
const passwordHash = '$2y$04$WzntZYjmI23kPwefZpxE0eiy8TcuJga1K3TgSq5W0eB1uZRc5Tv7a';

try {
  await fixture.start();
  fixture.readerCannotWrite();
  fixture.populateTypedRecords();
  fixture.populateMultiCollections();
  fixture.source.execute(`
    INSERT INTO platform_user (id,tenant_id,email,username,profile_id,status) VALUES
      ('${manager}','${SELECTED_ID}','migration-manager@example.invalid','Manager','${profile}','INACTIVE');
    UPDATE platform_user SET email=' MIGRATION-ALPHA@EXAMPLE.INVALID ', username=' Migration-Alpha ',
      manager_id='${manager}',created_by='system',updated_by='${manager}',created_at='2026-06-01T00:00:00Z',updated_at='2026-07-08T00:00:00Z' WHERE id='${user}';
    UPDATE user_credential SET password_hash='${passwordHash}', failed_attempts=2,
      locked_until='2026-07-07T03:00:00Z',password_changed_at='2026-07-07T03:00:00Z',created_at='2026-06-01T00:00:00Z',updated_at='2026-07-08T00:00:00Z'
      WHERE user_id='${user}';
    INSERT INTO profile_system_permission (id,tenant_id,profile_id,permission_name,granted) VALUES
      ('a1000000-0000-4000-8000-000000000088','${SELECTED_ID}','${profile}','API_ACCESS',true),
      ('a1000000-0000-4000-8000-000000000089','${SELECTED_ID}','${profile}','MANAGE_TENANTS',true),
      ('a1000000-0000-4000-8000-000000000090','${SELECTED_ID}','${profile}','VIEW_ALL_DATA',false);
    INSERT INTO user_api_token (id,tenant_id,user_id,name,token_prefix,token_hash,expires_at,revoked,revoked_at,created_at) VALUES
      ('${live}','${SELECTED_ID}','${user}','fixture-live','klt_test','${sha(raw)}','2037-01-01',false,NULL,'2026-06-01'),
      ('a1000000-0000-4000-8000-000000000083','${SELECTED_ID}','${user}','fixture-expired','klt_test','${sha('klt_test-expired-fixture')}','2026-07-01',false,NULL,'2026-06-01'),
      ('a1000000-0000-4000-8000-000000000084','${SELECTED_ID}','${user}','fixture-revoked','klt_test','${sha('klt_test-revoked-fixture')}','2037-01-01',true,'2026-07-07T00:00:00Z','2026-06-01'),
      ('a1000000-0000-4000-8000-000000000085','${SELECTED_ID}','${user}','fixture-invalid-retired','klt_test','invalid-synthetic-digest','2026-07-01',true,NULL,'2026-06-01');
  `);
  for (const explicit of [false,true]) {
    const policy = 'a1000000-0000-4000-8000-000000000091';
    if (explicit) fixture.source.execute(`INSERT INTO password_policy (id,tenant_id,min_length,max_length,require_uppercase,require_lowercase,require_digit,require_special,history_count,dictionary_check,personal_data_check,lockout_threshold,lockout_duration_minutes,max_age_days,mfa_required,created_at,updated_at) VALUES
      ('${policy}','${SELECTED_ID}',10,100,true,false,true,true,4,true,true,6,15,90,false,'2026-06-01T00:00:00Z','2026-07-08T00:00:00Z');`);
    const artifact = join(work, explicit ? 'explicit.knm' : 'implicit.knm');
    const before = fixture.fingerprints();
    const exported = fixture.invoke(converter, 'export', { artifact, artifactKeyFile:key });
    assert.notEqual(exported.status, 0);
    const report = JSON.parse(exported.stdout.trim());
    assert.ok(report.blockers.some((b) => b.code === 'PARTIAL_SYNTHETIC_EXPORT'));
    const verified = fixture.invoke(converter, 'verify', { artifact, artifactKeyFile:key });
    const verification = JSON.parse(verified.stdout.trim());
    assert.deepEqual(verification.identityProjection, {
      profiles:1,systemGrants:1,skippedSystemGrants:2,users:2,passwordCredentials:1,passwordHistories:1,
      personalAccessTokens:3,skippedInvalidPersonalAccessTokens:1,
      passwordPolicyRows: Number(explicit),passwordPolicySettings:9,passwordPolicyMinLengthStrengthened:true,
    });
    assert.equal(verification.migrationReady,false);

    const frames = independentFrames(readFileSync(artifact), keyBytes);
    const digest = createHash('sha256');
    for (const frame of [frames[0], frames.at(-1)]) {
      const length = Buffer.alloc(8);
      length.writeBigUInt64BE(BigInt(frame.encoded.length));
      digest.update(length).update(frame.encoded);
    }
    function identity(dataset, predicate = () => true) {
      const matches = frames.filter((f) => f.type === 'record' && f.data.dataset === dataset && predicate(f.data));
      assert.equal(matches.length,1);
      return matches[0].data.targetId;
    }
    assert.equal(frames[0].data.tenantSlug,SELECTED_TENANT);
    const expected = {
      policyId:explicit ? identity('public.password_policy') : null,
      userId:identity('public.platform_user',r=>r.legacyId===user),
      managerId:identity('public.platform_user',r=>r.legacyId===manager),
      profileId:identity('public.profile',r=>r.legacyId===profile),
      passwordId:identity('public.user_credential'),
      historyId:identity('public.password_history'),
      patId:identity('public.user_api_token',r=>r.legacyId===live),
    };
    const result = spawnSync(targetTest, [
      '--exact','tenancy::it::identity_migration::phase7_identity_artifact_to_target','--include-ignored',
    ], {
      encoding:'utf8',stdio:['ignore','pipe','pipe'],env:{
        ...process.env,
        KN_MIGRATION_SYNTHETIC_ARTIFACT:artifact,
        KN_MIGRATION_SYNTHETIC_KEY:key,
        KN_MIGRATION_SYNTHETIC_COMMITMENT:digest.digest('hex'),
        KN_MIGRATION_SYNTHETIC_IDENTITY_EXPECTED:JSON.stringify(expected),
      },
    });
    assert.equal(result.status,0,'isolated target identity stage failed: '+result.stderr+result.stdout);
    assert.match(result.stdout,/test result: ok\. 1 passed; 0 failed/);
    process.stdout.write(result.stdout);
    assert.deepEqual(fixture.fingerprints(),before,'source and unused target fixture must remain unchanged');
  }
} finally {
  keyBytes.fill(0);
  fixture.stop();
  rmSync(work,{recursive:true,force:true});
}
