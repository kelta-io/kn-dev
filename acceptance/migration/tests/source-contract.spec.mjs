// The source-contract acceptance tests execute a real converter binary against a fresh,
// synthetic, independently replayed source. Missing binary, fixture or result is a failure.
import { before, after, test } from 'node:test';
import assert from 'node:assert/strict';
import { existsSync, mkdtempSync, chmodSync, readFileSync, writeFileSync, rmSync, statSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { createHash, randomBytes } from 'node:crypto';
import {
  SourceFixture, SOURCE_TAG, SOURCE_COMMIT, SOURCE_VERSION, SOURCE_MIGRATION_COUNT,
  SELECTED_TENANT, SELECTED_ID, OTHER_ID,
} from '../support/source-fixture.mjs';
import { independentFrames } from '../support/artifact.mjs';

let fixture;
let converter;
let expected;
before(async () => {
  converter = process.env.KN_MIGRATION_CONVERTER;
  const reference = process.env.KN_MIGRATION_REFERENCE_REPO;
  assert.ok(converter && existsSync(converter), 'KN_MIGRATION_CONVERTER must name the built real converter executable');
  assert.ok(reference && existsSync(reference), 'KN_MIGRATION_REFERENCE_REPO must name a local tagged legacy source checkout');
  fixture = new SourceFixture(reference, process.env.KN_MIGRATION_FIXTURE_POSTGRES_IMAGE);
  await fixture.start();
  fixture.readerCannotWrite();
  expected = fixture.expectedCensus();
  assert.equal(expected['public.platform_user'], 1);
  assert.equal(expected['public.user_credential'], 1);
  assert.equal(expected['public.password_history'], 1);
  assert.equal(expected['public.mailbox'], 0);
  assert.equal(expected[SELECTED_TENANT + '.fixture_records'], 1);
});
after(() => fixture?.stop());

function invoke(command, options) {
  const beforeState = fixture.fingerprints();
  const result = fixture.invoke(converter, command, options);
  assert.deepEqual(fixture.fingerprints(), beforeState, 'source and target schema, ACLs and contents must remain unchanged');
  const output = result.stdout.trim();
  assert.ok(output, 'converter must emit its actual structured result even on refusal');
  let report;
  try {
    report = JSON.parse(output);
  } catch (error) {
    throw new Error('converter failed to emit a single JSON report: ' + error.message);
  }
  assert.equal(report.operation, command);
  assert.equal(report.migrationReady, false, 'source-contract report is never a migration acceptance pass');
  assert.ok(Array.isArray(report.blockers), 'report must account for blockers');
  return { status: result.status, report };
}

function assertSourceAccepted(result, historyKind, expectedCounts = expected, linkedSandboxCount = 0) {
  assert.equal(result.status, 0);
  const { report } = result;
  assert.equal(report.status, 'ready');
  assert.equal(report.blockers.length, 0);
  assert.equal(report.source.tag, SOURCE_TAG);
  assert.equal(report.source.commit, SOURCE_COMMIT);
  assert.equal(report.source.historyKind, historyKind);
  assert.equal(report.source.version, SOURCE_VERSION);
  assert.equal(report.source.migrationCount, SOURCE_MIGRATION_COUNT);
  assert.equal(report.census.selectedTenantCount, 1);
  assert.equal(report.census.linkedSandboxCount, linkedSandboxCount);
  const tables = report.census.tables;
  assert.ok(Array.isArray(tables), 'converter must account for actual scoped table counts');
  assert.equal(new Set(tables.map(({ table }) => table)).size, tables.length, 'one disposition per census table');
  const rows = new Map(tables.map((row) => [row.table, row]));
  for (const [name, selectedRows] of Object.entries(expectedCounts)) {
    if (!name.startsWith('public.')) continue;
    const row = rows.get(name);
    assert.ok(row, 'missing census table: ' + name);
    assert.equal(row.selectedRows, selectedRows, name + ': incorrect tenant-scoped count');
    assert.equal(typeof row.classification, 'string', name + ': missing mapping/retirement classification');
    assert.ok(row.classification.length > 0, name + ': empty classification');
  }
  // The public-safe labels deliberately omit collection/table and tenant names.
  const physical = tables.filter(({ table }) => /^physical\.collection-\d+$/.test(table));
  assert.equal(physical.length, 1, 'the peer physical schema must never appear in selected census');
  assert.equal(physical[0].selectedRows, expectedCounts[SELECTED_TENANT + '.fixture_records']);
}

function assertBlocked(result, code) {
  assert.notEqual(result.status, 0, 'source refusal must be a failing command');
  assert.equal(result.report.status, 'blocked');
  assert.ok(result.report.blockers.some((blocker) => blocker.code === code), 'expected blocker: ' + code);
}

function withSqlMutation(sql, undo, action) {
  fixture.source.execute(sql);
  try {
    action();
  } finally {
    fixture.source.execute(undo);
  }
}

test('accepts an exact fresh V1 followed by V162–V227 history and a scoped tenant census', () => {
  assertSourceAccepted(invoke('inspect'), 'fresh-v1');
});

test('accepts the independently reconstructed BASELINE@92 history followed by V162–V227', () => {
  fixture.changeHistory('baseline-v92');
  try {
    assertSourceAccepted(invoke('inspect'), 'baseline-v92');
  } finally {
    fixture.changeHistory('fresh-v1');
  }
});

test('explicitly accounts for nonempty scoped support, identity, alerting, workflow and history data', () => {
  fixture.addFeatureRows();
  try {
    const populated = fixture.expectedCensus();
    for (const table of ['mailbox', 'mailbox_thread', 'mailbox_message', 'mailbox_attachment', 'mailbox_inbound_event',
      'mailbox_escalation', 'mailbox_escalation_delivery', 'mailbox_escalation_contact', 'mailbox_auto_reply_decision',
      'oidc_provider', 'connected_app', 'user_api_token', 'email_log', 'email_suppression', 'flow', 'flow_execution',
      'environment', 'record_version', 'watch_target', 'watch', 'availability_state', 'alert', 'alert_delivery', 'seo_page',
      'analytics_event']) {
      assert.equal(populated['public.' + table], 1, 'synthetic fixture must exercise nonempty census: ' + table);
    }
    assertSourceAccepted(invoke('inspect'), 'fresh-v1', populated);
  } finally {
    fixture.removeFeatureRows();
  }
  assert.deepEqual(fixture.expectedCensus(), expected, 'feature fixture must leave no rows for later cases');
});

test('rejects an unknown source tag before any target writes', () => {
  assertBlocked(invoke('inspect', { tag: 'migration-source/unsupported-test' }), 'SOURCE_VERSION_UNSUPPORTED');
});

test('rejects a changed tagged migration checksum', () => {
  withSqlMutation(
    "UPDATE flyway_schema_history SET checksum=checksum+1 WHERE version='227';",
    "UPDATE flyway_schema_history SET checksum=checksum-1 WHERE version='227';",
    () => assertBlocked(invoke('inspect'), 'SOURCE_HISTORY_MISMATCH'),
  );
});

test('rejects a missing successful migration before any target writes', () => {
  const row = fixture.source.execute("SELECT row_to_json(h) FROM flyway_schema_history h WHERE version='200';").stdout.trim();
  assert.ok(row);
  // Preserve the original row verbatim for subsequent cases.
  const restore = "INSERT INTO flyway_schema_history SELECT * FROM json_populate_record(NULL::flyway_schema_history, '" + row.replaceAll("'", "''") + "'::json);";
  withSqlMutation(
    "DELETE FROM flyway_schema_history WHERE version='200';",
    restore,
    () => assertBlocked(invoke('inspect'), 'SOURCE_HISTORY_MISMATCH'),
  );
});

test('rejects an unexpected future version', () => {
  withSqlMutation(
    "INSERT INTO flyway_schema_history (installed_rank, version, description, type, script, checksum, installed_by, execution_time, success) VALUES (68,'228','unexpected','SQL','V228__unexpected.sql',1,'postgres',1,true);",
    "DELETE FROM flyway_schema_history WHERE version='228';",
    () => assertBlocked(invoke('inspect'), 'SOURCE_HISTORY_MISMATCH'),
  );
});

test('rejects a migration whose success marker is false', () => {
  withSqlMutation(
    "UPDATE flyway_schema_history SET success=false WHERE version='224';",
    "UPDATE flyway_schema_history SET success=true WHERE version='224';",
    () => assertBlocked(invoke('inspect'), 'SOURCE_HISTORY_MISMATCH'),
  );
});

test('rejects a renamed migration script with an otherwise exact checksum', () => {
  const migration = fixture.migrations.at(-1);
  withSqlMutation(
    "UPDATE flyway_schema_history SET script='V227__counterfeit.sql' WHERE version='227';",
    "UPDATE flyway_schema_history SET script='" + migration.file + "' WHERE version='227';",
    () => assertBlocked(invoke('inspect'), 'SOURCE_HISTORY_MISMATCH'),
  );
});

test('rejects a modified source schema column type, not just additional columns', () => {
  withSqlMutation(
    'ALTER TABLE public.collection ALTER COLUMN description TYPE varchar(600);',
    'ALTER TABLE public.collection ALTER COLUMN description TYPE varchar(500);',
    () => assertBlocked(invoke('inspect'), 'SOURCE_SCHEMA_DRIFT'),
  );
});

test('rejects a removed known foreign key', () => {
  withSqlMutation(
    'ALTER TABLE public.platform_user DROP CONSTRAINT platform_user_manager_id_fkey;',
    'ALTER TABLE public.platform_user ADD CONSTRAINT platform_user_manager_id_fkey FOREIGN KEY (manager_id) REFERENCES public.platform_user(id);',
    () => assertBlocked(invoke('inspect'), 'SOURCE_SCHEMA_DRIFT'),
  );
});

test('rejects a known successful migration order mismatch', () => {
  withSqlMutation(
    "UPDATE flyway_schema_history SET installed_rank=1000 WHERE version='162'; UPDATE flyway_schema_history SET installed_rank=2 WHERE version='163'; UPDATE flyway_schema_history SET installed_rank=3 WHERE version='162';",
    "UPDATE flyway_schema_history SET installed_rank=1000 WHERE version='162'; UPDATE flyway_schema_history SET installed_rank=3 WHERE version='163'; UPDATE flyway_schema_history SET installed_rank=2 WHERE version='162';",
    () => assertBlocked(invoke('inspect'), 'SOURCE_HISTORY_MISMATCH'),
  );
});

test('rejects an unknown table even if no rows exist', () => {
  withSqlMutation(
    'CREATE TABLE public.fixture_unknown (id text PRIMARY KEY, tenant_id text); GRANT SELECT ON public.fixture_unknown TO kn_migration_reader;',
    'DROP TABLE public.fixture_unknown;',
    () => assertBlocked(invoke('inspect'), 'SOURCE_SCHEMA_DRIFT'),
  );
});

test('rejects an unknown column even when all values are null', () => {
  withSqlMutation(
    'ALTER TABLE public.collection ADD COLUMN fixture_unknown text;',
    'ALTER TABLE public.collection DROP COLUMN fixture_unknown;',
    () => assertBlocked(invoke('inspect'), 'SOURCE_SCHEMA_DRIFT'),
  );
});

test('rejects a collection scope whose physical schema does not exist', () => {
  withSqlMutation(
    'ALTER SCHEMA "migration-alpha" RENAME TO fixture_wrong_schema;',
    'ALTER SCHEMA fixture_wrong_schema RENAME TO "migration-alpha";',
    () => assertBlocked(invoke('inspect'), 'SOURCE_SCHEMA_DRIFT'),
  );
});

test('rejects an unexpected column in the selected tenant’s physical data table', () => {
  withSqlMutation(
    'ALTER TABLE "migration-alpha".fixture_records ADD COLUMN fixture_unknown text;',
    'ALTER TABLE "migration-alpha".fixture_records DROP COLUMN fixture_unknown;',
    () => assertBlocked(invoke('inspect'), 'SOURCE_SCHEMA_DRIFT'),
  );
});

test('rejects a wrong physical field type', () => {
  withSqlMutation(
    `ALTER TABLE "migration-alpha".fixture_records ALTER COLUMN label TYPE bytea USING convert_to(label, 'UTF8');`,
    `ALTER TABLE "migration-alpha".fixture_records ALTER COLUMN label TYPE text USING convert_from(label, 'UTF8');`,
    () => assertBlocked(invoke('inspect'), 'SOURCE_SCHEMA_DRIFT'),
  );
});

test('rejects a missing active physical field column', () => {
  withSqlMutation(
    'ALTER TABLE "migration-alpha".fixture_records DROP COLUMN label;',
    `ALTER TABLE "migration-alpha".fixture_records ADD COLUMN label text; UPDATE "migration-alpha".fixture_records SET label='alpha';`,
    () => assertBlocked(invoke('inspect'), 'SOURCE_SCHEMA_DRIFT'),
  );
});

test('rejects a physical record with a peer tenant audit actor', () => {
  withSqlMutation(
    `UPDATE "migration-alpha".fixture_records SET created_by=(SELECT id FROM public.platform_user WHERE username='migration-beta');`,
    `UPDATE "migration-alpha".fixture_records SET created_by=(SELECT id FROM public.platform_user WHERE username='migration-alpha');`,
    () => assertBlocked(invoke('inspect'), 'SOURCE_CROSS_TENANT_REFERENCE'),
  );
});

test('does not select an unknown, source system, retired or sandbox tenant as eligible', () => {
  assertBlocked(invoke('inspect', { tenant: 'migration-missing' }), 'TENANT_NOT_FOUND');
  assertBlocked(invoke('inspect', { tenant: "migration-alpha' OR 1=1 --" }), 'TENANT_NOT_FOUND');
  for (const tenant of ['system', 'default', 'migration-retired', 'migration-sandbox']) {
    assertBlocked(invoke('inspect', { tenant }), 'TENANT_NOT_ELIGIBLE');
  }
});

test('refuses a selected tenant user whose manager belongs to another tenant', () => {
  fixture.crossTenantManager(true);
  try {
    assertBlocked(invoke('inspect'), 'SOURCE_CROSS_TENANT_REFERENCE');
  } finally {
    fixture.crossTenantManager(false);
  }
});

test('identifies an active linked child sandbox without treating its rows as selected data', () => {
  fixture.linkSandbox(true);
  try {
    const linked = fixture.expectedCensus();
    assert.equal(linked['public.environment'], 1);
    assertSourceAccepted(invoke('inspect'), 'fresh-v1', linked, 1);
    assertBlocked(invoke('plan'), 'SANDBOX_RECREATION_REQUIRED');
  } finally {
    fixture.linkSandbox(false);
  }
});

test('rejects a source fixture role granted a write privilege, even though the snapshot is read-only', () => {
  withSqlMutation(
    'GRANT UPDATE ON public.tenant TO kn_migration_reader;',
    'REVOKE UPDATE ON public.tenant FROM kn_migration_reader;',
    () => assertBlocked(invoke('inspect'), 'SOURCE_ROLE_NOT_READ_ONLY'),
  );
});

test('refuses the synthetic DSNs without an explicit synthetic mode', () => {
  assertBlocked(invoke('inspect', { synthetic: false }), 'SOURCE_DESCRIPTOR_UNVERIFIED');
});

test('unimplemented mutation stages emit a blocked result without writing anything', () => {
  for (const operation of ['export', 'import', 'verify', 'activate']) {
    assertBlocked(invoke(operation), 'STAGE_NOT_IMPLEMENTED');
  }
});

test('refuses a plan against an unrelated canary database and preserves all its contents', () => {
  assertBlocked(invoke('plan'), 'TARGET_INVALID');
});


test('blocks active malformed PAT digests during mapping planning', () => {
  withSqlMutation(
    `INSERT INTO user_api_token (id,tenant_id,user_id,name,token_prefix,token_hash,expires_at) SELECT 'a1000000-0000-4000-8000-000000000099',tenant_id,id,'fixture PAT','fixture','malformed',now()+interval '1 day' FROM public.platform_user WHERE username='migration-alpha';`,
    `DELETE FROM user_api_token WHERE id='a1000000-0000-4000-8000-000000000099';`,
    () => assertBlocked(invoke('plan'), 'PAT_HASH_UNSUPPORTED'),
  );
});

test('blocks unsupported legacy password verifiers during mapping planning', () => {
  const credential = fixture.source.execute("SELECT password_hash FROM public.user_credential WHERE user_id=(SELECT id FROM public.platform_user WHERE username='migration-alpha');").stdout.trim();
  withSqlMutation(
    `UPDATE user_credential SET password_hash='fixture-malformed' WHERE user_id=(SELECT id FROM public.platform_user WHERE username='migration-alpha');`,
    `UPDATE user_credential SET password_hash='${credential.replaceAll("'", "''")}' WHERE user_id=(SELECT id FROM public.platform_user WHERE username='migration-alpha');`,
    () => assertBlocked(invoke('plan'), 'PASSWORD_VERIFIER_UNSUPPORTED'),
  );
});




test('synthetic partial export creates an authenticated scoped artifact and stable UUIDv7 identity map without target writes', () => {
  const work = mkdtempSync(join(tmpdir(), 'kn-migration-artifact-'));
  chmodSync(work, 0o700);
  const artifact = join(work, 'diagnostic.knm');
  const artifactKeyFile = join(work, 'key');
  const key = randomBytes(32);
  writeFileSync(artifactKeyFile, key, { mode: 0o600, flag: 'wx' });
  try {
    const exported = invoke('export', { artifact, artifactKeyFile });
    assertBlocked(exported, 'PARTIAL_SYNTHETIC_EXPORT');
    assertBlocked(exported, 'MAPPERS_NOT_IMPLEMENTED');
    assert.equal(exported.report.diagnosticArtifact.integrityVerified, false);
    assert.equal(statSync(artifact).mode & 0o777, 0o600);
    const bytes = readFileSync(artifact);
    assert.equal(bytes.includes(Buffer.from('migration-alpha@example.invalid')), false, 'source rows must be encrypted');
    assert.equal(bytes.includes(Buffer.from(SELECTED_ID)), false, 'legacy identity mapping must be encrypted');
    const frames = independentFrames(bytes, key);
    assert.equal(frames[0].type, 'header');
    assert.equal(frames[0].data.tenantId, SELECTED_ID);
    assert.equal(frames[0].data.expectedCounts['public.password_policy'], 0);
    assert.equal(frames[0].data.kind, 'synthetic-partial-v4');
    assert.deepEqual(frames[0].data.physicalCollections, { 'physical.collection-1': 'a1000000-0000-4000-8000-000000000004' });
    assert.equal(frames.at(-1).type, 'end');
    assert.ok(frames[0].data.snapshot);
    assert.ok(frames[0].data.snapshotTime);
    assert.match(frames[0].data.sourceSchemaDigest, /^[0-9a-f]{64}$/);
    const digest = createHash('sha256');
    const datasetDigests = new Map();
    function updateDigest(hasher, bytes) {
      const length = Buffer.alloc(8);
      length.writeBigUInt64BE(BigInt(bytes.length));
      hasher.update(length).update(bytes);
    }
    for (const dataset of Object.keys(frames[0].data.expectedCounts)) {
      const hasher = createHash('sha256');
      updateDigest(hasher, Buffer.from(dataset));
      datasetDigests.set(dataset, hasher);
    }
    for (const frame of frames.filter(({ type }) => type === 'record')) {
      updateDigest(digest, frame.encoded);
      updateDigest(datasetDigests.get(frame.data.dataset), frame.encoded);
    }
    assert.equal(digest.digest('hex'), frames.at(-1).data.payloadSha256);
    assert.deepEqual(Object.fromEntries([...datasetDigests].map(([dataset, hasher]) => [dataset, hasher.digest('hex')])), frames.at(-1).data.datasetSha256);
    const rows = frames.filter((frame) => frame.type === 'record').map((frame) => frame.data);
    assert.equal(rows.length, exported.report.diagnosticArtifact.rowCount);
    assert.equal(new Set(rows.map(({ targetId }) => targetId)).size, rows.length);
    for (const row of rows) {
      assert.match(row.targetId, /^[\da-f]{8}-[\da-f]{4}-7[\da-f]{3}-[89ab][\da-f]{3}-[\da-f]{12}$/);
      assert.ok(!row.rowJson.includes(OTHER_ID), 'peer tenant identity cannot enter encrypted source projection');
      const data = JSON.parse(row.rowJson);
      if (data.tenant_id != null) assert.equal(data.tenant_id, SELECTED_ID);
      assert.equal(data.id, row.legacyId);
      assert.equal(Object.hasOwn(data, 'email_verification_token'), false);
      assert.equal(Object.hasOwn(data, 'reset_token'), false);
    }
    assert.equal(rows.filter((row) => row.dataset === 'public.platform_user').length, 1);
    assert.equal(rows.filter((row) => row.dataset === 'public.user_credential').length, 1);
    assert.equal(rows.filter((row) => row.dataset === 'physical.collection-1').length, 1);
    const verified = invoke('verify', { artifact, artifactKeyFile });
    assertBlocked(verified, 'TARGET_VERIFICATION_NOT_IMPLEMENTED');
    assert.equal(verified.report.diagnosticArtifact.integrityVerified, true);
    assert.equal(verified.report.diagnosticArtifact.runId, exported.report.diagnosticArtifact.runId);
    assert.equal(verified.report.diagnosticArtifact.rowCount, rows.length);
    assert.deepEqual(verified.report.identityProjection, {
      profiles: 1, systemGrants: 0, skippedSystemGrants: 0, users: 1, passwordCredentials: 1, passwordHistories: 1, passwordPolicyRows: 0, passwordPolicySettings: 9, passwordPolicyMinLengthStrengthened: true, personalAccessTokens: 0, skippedInvalidPersonalAccessTokens: 0,
    });
    assert.ok(!JSON.stringify(verified.report).includes('migration-alpha@example.invalid'));

    const otherScope = invoke('verify', { tenant: 'migration-beta', artifact, artifactKeyFile });
    assertBlocked(otherScope, 'ARTIFACT_INTEGRITY_FAILED');
    const wrongKey = join(work, 'wrong-key');
    writeFileSync(wrongKey, randomBytes(32), { mode: 0o600, flag: 'wx' });
    assertBlocked(invoke('verify', { artifact, artifactKeyFile: wrongKey }), 'ARTIFACT_INTEGRITY_FAILED');
    chmodSync(wrongKey, 0o644);
    assertBlocked(invoke('verify', { artifact, artifactKeyFile: wrongKey }), 'ARTIFACT_KEY_INVALID');
    const tampered = join(work, 'tampered.knm');
    const changed = Buffer.from(bytes);
    changed[changed.length - 5] ^= 1;
    writeFileSync(tampered, changed, { mode: 0o600, flag: 'wx' });
    assertBlocked(invoke('verify', { artifact: tampered, artifactKeyFile }), 'ARTIFACT_INTEGRITY_FAILED');
    const truncated = join(work, 'truncated.knm');
    writeFileSync(truncated, bytes.subarray(0, -10), { mode: 0o600, flag: 'wx' });
    assertBlocked(invoke('verify', { artifact: truncated, artifactKeyFile }), 'ARTIFACT_INTEGRITY_FAILED');
    assertBlocked(invoke('export', { artifact, artifactKeyFile }), 'ARTIFACT_EXPORT_FAILED');
    assert.deepEqual(readFileSync(artifact), bytes, 'a repeated export cannot overwrite a durable run identity map');
    const noArtifact = join(work, 'non-synthetic.knm');
    const refused = fixture.invoke(converter, 'export', { synthetic: false, artifact: noArtifact, artifactKeyFile });
    assert.notEqual(refused.status, 0);
    assert.equal(existsSync(noArtifact), false, 'only the explicit synthetic operation can export partial data');
  } finally {
    key.fill(0);
    rmSync(work, { recursive: true, force: true });
  }
});


test('authenticated identity projection accounts for a PAT and rejects an unsupported digest without exposing it', () => {
  const work = mkdtempSync(join(tmpdir(), 'kn-migration-identity-'));
  chmodSync(work, 0o700);
  const artifactKeyFile = join(work, 'key');
  const key = randomBytes(32);
  writeFileSync(artifactKeyFile, key, { mode: 0o600, flag: 'wx' });
  const digest = createHash('sha256').update('klt_test-synthetic-fixture-token').digest('hex').toUpperCase();
  const tokenId = 'a1000000-0000-4000-8000-000000000098';
  try {
    withSqlMutation(
      `INSERT INTO user_api_token (id,tenant_id,user_id,name,token_prefix,token_hash,expires_at,revoked) SELECT '${tokenId}',tenant_id,id,'Synthetic fixture token','klt_test','${digest}','2030-01-01',true FROM public.platform_user WHERE username='migration-alpha';`,
      `DELETE FROM user_api_token WHERE id='${tokenId}';`,
      () => {
        const artifact = join(work, 'with-pat.knm');
        assertBlocked(invoke('export', { artifact, artifactKeyFile }), 'PARTIAL_SYNTHETIC_EXPORT');
        const verified = invoke('verify', { artifact, artifactKeyFile });
        assertBlocked(verified, 'TARGET_VERIFICATION_NOT_IMPLEMENTED');
        assert.deepEqual(verified.report.identityProjection, {
          profiles: 1, systemGrants: 0, skippedSystemGrants: 0, users: 1, passwordCredentials: 1, passwordHistories: 1, passwordPolicyRows: 0, passwordPolicySettings: 9, passwordPolicyMinLengthStrengthened: true, personalAccessTokens: 1, skippedInvalidPersonalAccessTokens: 0,
        });
        const report = JSON.stringify(verified.report);
        assert.ok(!report.includes(digest) && !report.includes(digest.toLowerCase()));
        assert.ok(!report.includes(tokenId) && !report.includes('Synthetic fixture token'));
        withSqlMutation(
          `UPDATE user_api_token SET token_hash='unsupported-fixture',revoked=false WHERE id='${tokenId}';`,
          `UPDATE user_api_token SET token_hash='${digest}',revoked=true WHERE id='${tokenId}';`,
          () => {
            const unsupported = join(work, 'invalid-pat.knm');
            assertBlocked(invoke('export', { artifact: unsupported, artifactKeyFile }), 'PARTIAL_SYNTHETIC_EXPORT');
            const refused = invoke('verify', { artifact: unsupported, artifactKeyFile });
            assertBlocked(refused, 'PAT_HASH_UNSUPPORTED');
            assert.equal(refused.report.identityProjection, undefined);
            assert.ok(!JSON.stringify(refused.report).includes('unsupported-fixture'));
          },
        );
      },
    );
  } finally {
    key.fill(0);
    rmSync(work, { recursive: true, force: true });
  }
});


test('planning rejects a username equal to another user’s normalized email', () => {
  const userId = 'a1000000-0000-4000-8000-000000000097';
  withSqlMutation(
    `INSERT INTO platform_user (id, tenant_id, email, username) VALUES ('${userId}', '${SELECTED_ID}', 'alias@example.invalid', 'MIGRATION-ALPHA@EXAMPLE.INVALID');`,
    `DELETE FROM platform_user WHERE id='${userId}';`,
    () => assertBlocked(invoke('plan'), 'IDENTITY_LOGIN_COLLISION'),
  );
});

test('planning rejects a password verifier without an original password clock', () => {
  withSqlMutation(
    "UPDATE user_credential SET password_changed_at=NULL WHERE user_id=(SELECT id FROM public.platform_user WHERE username='migration-alpha');",
    "UPDATE user_credential SET password_changed_at='2026-07-07T03:00:00Z' WHERE user_id=(SELECT id FROM public.platform_user WHERE username='migration-alpha');",
    () => assertBlocked(invoke('plan'), 'PASSWORD_CLOCK_UNRESOLVED'),
  );
});


test('authenticated explicit password policy preserves scope and refuses unsupported semantics', () => {
  const work = mkdtempSync(join(tmpdir(), 'kn-migration-policy-'));
  const artifactKeyFile = join(work, 'key');
  const key = randomBytes(32);
  writeFileSync(artifactKeyFile, key, { mode: 0o600, flag: 'wx' });
  const id = 'a1000000-0000-4000-8000-000000000091';
  const peer = 'b1000000-0000-4000-8000-000000000091';
  try {
    withSqlMutation(`INSERT INTO password_policy (id,tenant_id,min_length,max_length,require_uppercase,require_lowercase,require_digit,require_special,history_count,dictionary_check,personal_data_check,lockout_threshold,lockout_duration_minutes,max_age_days,mfa_required,created_at,updated_at) VALUES
      ('${id}','${SELECTED_ID}',10,100,true,false,true,true,4,true,true,6,15,90,false,'2026-06-01T00:00:00Z','2026-07-08T00:00:00Z'),
      ('${peer}','${OTHER_ID}',14,128,false,false,false,false,3,true,true,5,30,NULL,false,'2026-06-01T00:00:00Z','2026-07-08T00:00:00Z');`,
      `DELETE FROM password_policy WHERE id IN ('${id}','${peer}');`, () => {
        const artifact = join(work, 'policy.knm');
        assertBlocked(invoke('export', { artifact, artifactKeyFile }), 'PARTIAL_SYNTHETIC_EXPORT');
        const rows = independentFrames(readFileSync(artifact), key).filter(f=>f.type==='record' && f.data.dataset==='public.password_policy');
        assert.equal(rows.length,1);
        assert.equal(rows[0].data.legacyId,id);
        const verified = invoke('verify', { artifact, artifactKeyFile });
        assertBlocked(verified, 'TARGET_VERIFICATION_NOT_IMPLEMENTED');
        assert.equal(verified.report.identityProjection.passwordPolicyRows,1);
        assert.equal(verified.report.identityProjection.passwordPolicySettings,9);
        assert.equal(verified.report.identityProjection.passwordPolicyMinLengthStrengthened,true);
        assert.ok(!JSON.stringify(verified.report).includes(id));
        for (const [field, bad, original, code] of [
          ['mfa_required','true','false','PASSWORD_POLICY_MFA_UNSUPPORTED'],
          ['max_age_days','0','90','PASSWORD_POLICY_VALUE_UNSUPPORTED'],
          ['min_length','7','10','PASSWORD_POLICY_VALUE_UNSUPPORTED'],
          ['lockout_duration_minutes','1','15','PASSWORD_POLICY_VALUE_UNSUPPORTED'],
        ]) {
          withSqlMutation(`UPDATE password_policy SET ${field}=${bad} WHERE id='${id}';`,
            `UPDATE password_policy SET ${field}=${original} WHERE id='${id}';`, () => {
              assertBlocked(invoke('plan'),code);
              const artifact = join(work,field+'.knm');
              assertBlocked(invoke('export',{artifact,artifactKeyFile}),'PARTIAL_SYNTHETIC_EXPORT');
              const refused = invoke('verify',{artifact,artifactKeyFile});
              assertBlocked(refused,code);
              assert.equal(refused.report.identityProjection,undefined);
            });
        }
      });
  } finally {
    key.fill(0);
    rmSync(work,{recursive:true,force:true});
  }
});
