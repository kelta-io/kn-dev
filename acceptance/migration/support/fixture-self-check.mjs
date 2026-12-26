// An explicit fixture-only sanity check: never emits a migration or Phase 7 gate verdict.
import assert from 'node:assert/strict';
import { SourceFixture, SOURCE_MIGRATION_COUNT, SELECTED_TENANT, flywayChecksum } from './source-fixture.mjs';

assert.equal(flywayChecksum('123456789'), -873187034);
assert.equal(flywayChecksum('1234\r\n56789\r\n'), -873187034);
assert.equal(flywayChecksum('\uFEFF1234\n56789'), -873187034);
const reference = process.env.KN_MIGRATION_REFERENCE_REPO;
assert.ok(reference, 'KN_MIGRATION_REFERENCE_REPO is required');
const fixture = new SourceFixture(reference, process.env.KN_MIGRATION_FIXTURE_POSTGRES_IMAGE);
try {
  await fixture.start();
  fixture.readerCannotWrite();
  assert.equal(Number(fixture.source.execute('SELECT count(*) FROM flyway_schema_history;').stdout.trim()), SOURCE_MIGRATION_COUNT);
  fixture.changeHistory('baseline-v92');
  assert.equal(fixture.source.execute("SELECT version || '|' || type || '|' || (checksum IS NULL)::text FROM flyway_schema_history WHERE installed_rank=1;").stdout.trim(), '92|BASELINE|true');
  fixture.changeHistory('fresh-v1');
  assert.equal(fixture.source.execute("SELECT version || '|' || type FROM flyway_schema_history WHERE installed_rank=1;").stdout.trim(), '1|SQL');
  const expected = fixture.expectedCensus();
  assert.equal(expected['public.platform_user'], 1);
  assert.equal(expected['public.user_credential'], 1);
  assert.equal(expected['public.password_history'], 1);
  assert.equal(expected['public.mailbox'], 0);
  assert.equal(expected[SELECTED_TENANT + '.fixture_records'], 1);
  fixture.addFeatureRows();
  assert.equal(fixture.expectedCensus()['public.mailbox_attachment'], 1);
  assert.equal(fixture.expectedCensus()['public.alert_delivery'], 1);
  fixture.removeFeatureRows();
  assert.deepEqual(fixture.expectedCensus(), expected);
  assert.deepEqual(fixture.fingerprints(), fixture.fingerprints());
  console.log('Synthetic fixture replay and isolation verified (' + SOURCE_MIGRATION_COUNT + ' migrations, ' +
    Object.keys(expected).length + ' census entries). No converter or Phase 7 acceptance was run.');
} finally {
  fixture.stop();
}
