// A disposable synthetic legacy database. No input accepts an existing database or container.
// Replays the exact candidate SQL files independently of the converter under test. It writes
// a synthetic Flyway history using the same line-based CRC32 algorithm as Flyway 11.
import { spawnSync } from 'node:child_process';
import { randomBytes, createHash } from 'node:crypto';
import assert from 'node:assert/strict';
import { setTimeout as sleep } from 'node:timers/promises';

export const SOURCE_TAG = 'migration-source/v227-8c7ea76';
export const SOURCE_COMMIT = '8c7ea76e978892002741c76c426acbaf84186321';
export const SOURCE_VERSION = '227';
export const SOURCE_MIGRATION_COUNT = 67;
export const SELECTED_TENANT = 'migration-alpha';
export const SELECTED_ID = 'a1000000-0000-4000-8000-000000000001';
export const OTHER_ID = 'b1000000-0000-4000-8000-000000000001';
export const SANDBOX_ID = 'c1000000-0000-4000-8000-000000000001';
const A_USER = 'a1000000-0000-4000-8000-000000000002';
const B_USER = 'b1000000-0000-4000-8000-000000000002';
const MIGRATION_DIR = 'kelta-worker/src/main/resources/db/migration';

function run(command, args, { input, env, allowFailure = false } = {}) {
  const result = spawnSync(command, args, {
    input, env, encoding: 'utf8', timeout: 180000, maxBuffer: 64 * 1024 * 1024,
  });
  if (result.error) throw new Error(command + ' execution failed: ' + result.error.message);
  if (!allowFailure && result.status !== 0) {
    throw new Error(command + ' failed (exit ' + result.status + '): ' + result.stderr);
  }
  return result;
}

function docker(args, options) {
  return run('docker', args, options).stdout.trim();
}

function reference(repo, args) {
  return run('git', ['-C', repo, ...args]).stdout;
}

function sqlQuote(text) {
  return "'" + text.replaceAll("'", "''") + "'";
}

function identifier(text) {
  // Names come from pg_catalog or from fixed fixtures, never from shell/tenant request input.
  return '"' + text.replaceAll('"', '""') + '"';
}

export function flywayChecksum(sql) {
  let crc = -1;
  const text = sql.replace(/^\uFEFF/, '');
  for (const line of text.split(/\r\n|\n|\r/)) {
    // Flyway reads lines and updates CRC32 over UTF-8 bytes without line endings.
    for (const byte of Buffer.from(line, 'utf8')) {
      crc ^= byte;
      for (let bit = 0; bit < 8; bit++) {
        crc = (crc >>> 1) ^ ((crc & 1) ? 0xedb88320 : 0);
      }
    }
  }
  return (crc ^ -1) | 0;
}

export function referenceMigrations(repo) {
  assert.equal(reference(repo, ['rev-parse', SOURCE_COMMIT + '^{commit}']).trim(), SOURCE_COMMIT);
  // If the candidate tag is present in the checkout, it must still point at the pinned commit.
  const tag = run('git', ['-C', repo, 'rev-parse', 'refs/tags/' + SOURCE_TAG + '^{commit}'], { allowFailure: true });
  if (tag.status === 0) assert.equal(tag.stdout.trim(), SOURCE_COMMIT);
  const migrations = reference(repo, ['ls-tree', '-r', '--name-only', SOURCE_COMMIT, MIGRATION_DIR])
    .trim().split('\n')
    .map((path) => ({ path, file: path.split('/').at(-1) }))
    .filter(({ file }) => /^V\d+__.*\.sql$/.test(file))
    .map(({ path, file }) => {
      const [, version, description] = /^V(\d+)__(.*)\.sql$/.exec(file);
      const sql = reference(repo, ['show', SOURCE_COMMIT + ':' + path]);
      return { file, version, description: description.replaceAll('_', ' '), sql, checksum: flywayChecksum(sql) };
    })
    .sort((a, b) => Number(a.version) - Number(b.version));
  assert.deepEqual(migrations.map(({ version }) => Number(version)), [1, ...Array.from({ length: 66 }, (_, i) => i + 162)]);
  assert.equal(migrations.length, SOURCE_MIGRATION_COUNT);
  return migrations;
}

class PostgresFixture {
  constructor(name, image, database, user) {
    this.name = name;
    this.database = database;
    this.user = user;
    this.image = image;
    this.password = randomBytes(24).toString('hex');
    this.id = null;
  }

  async start() {
    this.id = docker([
      'run', '--rm', '--detach', '--name', this.name,
      '--label', 'kn-migration-synthetic-fixture=' + this.name,
      '--publish', '127.0.0.1::5432',
      '--env', 'POSTGRES_PASSWORD', '--env', 'POSTGRES_DB=' + this.database,
      '--env', 'POSTGRES_USER=' + this.user, this.image,
    ], { env: { ...process.env, POSTGRES_PASSWORD: this.password } });
    let ready = false;
    for (let attempt = 0; attempt < 90; attempt++) {
      // Use TCP to ensure readiness is of the final listener, not temporary initdb postmaster.
      const check = run('docker', ['exec', this.id, 'pg_isready', '-h', '127.0.0.1', '-U', this.user, '-d', this.database], { allowFailure: true });
      if (check.status === 0) {
        ready = true;
        break;
      }
      await sleep(1000);
    }
    assert.ok(ready, 'fixture Postgres failed to start');
    const port = docker(['port', this.id, '5432/tcp']);
    assert.match(port, /^127\.0\.0\.1:\d+$/);
    this.port = port.split(':').at(-1);
  }

  execute(sql, options = {}) {
    return run('docker', ['exec', '-i', this.id, 'psql', '-X', '-q', '-A', '-t', '-v',
      'ON_ERROR_STOP=1', '-U', this.user, '-d', this.database], { input: sql, ...options });
  }

  readerExecute(sql, password) {
    return run('docker', ['exec', '-i', '-e', 'PGPASSWORD', this.id, 'psql', '-X', '-q', '-A', '-t',
      '-v', 'ON_ERROR_STOP=1', '-h', '127.0.0.1', '-U', 'kn_migration_reader', '-d', this.database],
      { input: sql, env: { ...process.env, PGPASSWORD: password }, allowFailure: true });
  }

  dsn(user, password) {
    return 'postgresql://' + user + ':' + password + '@127.0.0.1:' + this.port + '/' + this.database;
  }

  // Compare the entire fixture schema/contents, not merely one counter. Modern pg_dump uses
  // random \restrict keys so strip only those framing lines, keeping all database contents.
  fingerprint() {
    const dump = docker(['exec', this.id, 'pg_dump', '-U', this.user, '-d', this.database,
      '--no-blobs']);
    const stable = dump.split('\n').filter((line) => !/^\\(?:un)?restrict\s/.test(line)).join('\n');
    return createHash('sha256').update(stable).digest('hex');
  }

  stop() {
    if (this.id !== null) {
      docker(['rm', '-f', this.id]);
      this.id = null;
    }
  }
}

function historySql(migrations) {
  let sql = `
    CREATE TABLE public.flyway_schema_history (
      installed_rank int NOT NULL PRIMARY KEY,
      version varchar(50),
      description varchar(200) NOT NULL,
      type varchar(20) NOT NULL,
      script varchar(1000) NOT NULL,
      checksum integer,
      installed_by varchar(100) NOT NULL,
      installed_on timestamp NOT NULL DEFAULT now(),
      execution_time int NOT NULL,
      success boolean NOT NULL
    );
  `;
  for (const [index, migration] of migrations.entries()) {
    const { version, description, file, checksum } = migration;
    sql += 'INSERT INTO public.flyway_schema_history (installed_rank, version, description, type, script, checksum, installed_by, execution_time, success) VALUES (' +
      [index + 1, sqlQuote(version), sqlQuote(description), "'SQL'", sqlQuote(file), checksum, "'postgres'", 1, 'true'].join(', ') + ');\n';
  }
  return sql;
}

function fixtureRows() {
  // Synthetic tenant A and unrelated tenant B have different row counts (including tenantless
  // credentials). This catches accidentally counting an entire table or following a foreign
  // parent. Sandbox can only be recreated. The real source seed is from the tagged baseline.
  return `
    INSERT INTO tenant (id, slug, name, status, parent_tenant_id) VALUES
      ('${SELECTED_ID}', '${SELECTED_TENANT}', 'Migration fixture A', 'ACTIVE', NULL),
      ('${OTHER_ID}', 'migration-beta', 'Migration fixture B', 'ACTIVE', NULL),
      ('${SANDBOX_ID}', 'migration-sandbox', 'Migration sandbox fixture', 'ACTIVE', '${OTHER_ID}'),
      ('d1000000-0000-4000-8000-000000000001', 'migration-retired', 'Retired fixture', 'DECOMMISSIONED', NULL);

    INSERT INTO profile (id, tenant_id, name) VALUES
      ('a1000000-0000-4000-8000-000000000003', '${SELECTED_ID}', 'Fixture operator'),
      ('b1000000-0000-4000-8000-000000000003', '${OTHER_ID}', 'Peer operator');

    INSERT INTO platform_user (id, tenant_id, email, username, profile_id) VALUES
      ('${A_USER}', '${SELECTED_ID}', 'migration-alpha@example.invalid', 'migration-alpha', 'a1000000-0000-4000-8000-000000000003'),
      ('${B_USER}', '${OTHER_ID}', 'migration-beta@example.invalid', 'migration-beta', 'b1000000-0000-4000-8000-000000000003'),
      ('b1000000-0000-4000-8000-000000000004', '${OTHER_ID}', 'migration-peer@example.invalid', 'migration-peer', 'b1000000-0000-4000-8000-000000000003');

    INSERT INTO user_credential (user_id, password_hash, password_changed_at) VALUES
      ('${A_USER}', '$2b$04$wveRMxj2Uyt7FRG/g7h9/uA1IHL0ur/J1Zoq9Y5lFbtcK959lE4ka', '2026-07-07T03:00:00Z'),
      ('${B_USER}', '$2b$04$wveRMxj2Uyt7FRG/g7h9/uA1IHL0ur/J1Zoq9Y5lFbtcK959lE4ka', '2026-07-07T03:00:00Z');
    INSERT INTO password_history (user_id, password_hash) VALUES
      ('${A_USER}', '$2b$04$wveRMxj2Uyt7FRG/g7h9/uA1IHL0ur/J1Zoq9Y5lFbtcK959lE4ka'),
      ('${B_USER}', '$2b$04$wveRMxj2Uyt7FRG/g7h9/uA1IHL0ur/J1Zoq9Y5lFbtcK959lE4ka'),
      ('${B_USER}', '$2b$04$wveRMxj2Uyt7FRG/g7h9/uA1IHL0ur/J1Zoq9Y5lFbtcK959lE4ka');

    INSERT INTO collection (id, name, tenant_id) VALUES
      ('a1000000-0000-4000-8000-000000000004', 'fixture_records', '${SELECTED_ID}'),
      ('b1000000-0000-4000-8000-000000000005', 'fixture_records', '${OTHER_ID}');
    INSERT INTO field (id, collection_id, name, type, column_name, tenant_id) VALUES
      ('a1000000-0000-4000-8000-000000000005', 'a1000000-0000-4000-8000-000000000004', 'label', 'STRING', 'label', '${SELECTED_ID}'),
      ('b1000000-0000-4000-8000-000000000006', 'b1000000-0000-4000-8000-000000000005', 'label', 'STRING', 'label', '${OTHER_ID}');

    CREATE SCHEMA "migration-alpha";
    CREATE SCHEMA "migration-beta";
    CREATE TABLE "migration-alpha".fixture_records (
      id varchar(36) PRIMARY KEY, created_by varchar(36), updated_by varchar(36),
      created_at timestamp NOT NULL, updated_at timestamp NOT NULL, record_type_id varchar(36),
      label text
    );
    CREATE TABLE "migration-beta".fixture_records (LIKE "migration-alpha".fixture_records INCLUDING ALL);
    INSERT INTO "migration-alpha".fixture_records VALUES
      ('a1000000-0000-4000-8000-000000000006', '${A_USER}', '${A_USER}', '2026-01-01', '2026-01-01', NULL, 'alpha');
    INSERT INTO "migration-beta".fixture_records VALUES
      ('b1000000-0000-4000-8000-000000000007', '${B_USER}', '${B_USER}', '2026-01-01', '2026-01-01', NULL, 'beta'),
      ('b1000000-0000-4000-8000-000000000008', '${B_USER}', '${B_USER}', '2026-01-01', '2026-01-01', NULL, 'peer');

    INSERT INTO mailbox (id, tenant_id, name, address, webhook_key, active) VALUES
      ('b1000000-0000-4000-8000-000000000009', '${OTHER_ID}', 'Unrelated support inbox',
       'other-mailbox@example.invalid', 'synthetic-mailbox-key', true);
  `;
}

export class SourceFixture {
  constructor(repo, image = 'postgres:15') {
    const id = randomBytes(8).toString('hex');
    this.source = new PostgresFixture('kn-migration-source-' + id, image, 'kn_migration_source', 'postgres');
    this.target = new PostgresFixture('kn-migration-target-' + id, image, 'kn_migration_target', 'kn_migration_target_owner');
    this.readerPassword = randomBytes(24).toString('hex');
    this.migrations = referenceMigrations(repo);
  }

  async start() {
    try {
      const starts = await Promise.allSettled([this.source.start(), this.target.start()]);
      for (const start of starts) {
        if (start.status === 'rejected') throw start.reason;
      }
      for (const migration of this.migrations) {
        // Execute each SQL file without rewriting or silently excluding any statements.
        this.source.execute(migration.sql);
      }
      this.source.execute(historySql(this.migrations));
      this.source.execute(fixtureRows());
      this.source.execute(`
        CREATE ROLE kn_migration_reader LOGIN PASSWORD '${this.readerPassword}' NOSUPERUSER
          NOINHERIT NOCREATEDB NOCREATEROLE BYPASSRLS;
        ALTER ROLE kn_migration_reader SET default_transaction_read_only = on;
        REVOKE CREATE ON SCHEMA public FROM PUBLIC;
        GRANT USAGE ON SCHEMA public, "migration-alpha", "migration-beta" TO kn_migration_reader;
        GRANT SELECT ON ALL TABLES IN SCHEMA public, "migration-alpha", "migration-beta" TO kn_migration_reader;
      `);
      // This canary database intentionally has no KN schema; only refusal/no-write behavior is
      // claimed for plan. Positive plan/import requires the actual independently migrated KN DB.
      this.target.execute("CREATE TABLE migration_target_canary (id integer PRIMARY KEY, marker text NOT NULL); INSERT INTO migration_target_canary VALUES (1, 'unchanged');");
    } catch (error) {
      this.stop();
      throw error;
    }
  }

  stop() {
    try {
      this.source.stop();
    } finally {
      this.target.stop();
    }
  }

  get sourceDsn() { return this.source.dsn('kn_migration_reader', this.readerPassword); }
  get targetDsn() { return this.target.dsn(this.target.user, this.target.password); }

  changeHistory(kind) {
    const first = this.migrations[0];
    if (kind === 'baseline-v92') {
      this.source.execute("UPDATE flyway_schema_history SET version='92', description='<< Flyway Baseline >>', type='BASELINE', script='<< Flyway Baseline >>', checksum=NULL WHERE installed_rank=1;");
    } else if (kind === 'fresh-v1') {
      this.source.execute('UPDATE flyway_schema_history SET version=' + sqlQuote(first.version) +
        ', description=' + sqlQuote(first.description) + ", type='SQL', script=" + sqlQuote(first.file) +
        ', checksum=' + first.checksum + ' WHERE installed_rank=1;');
    } else {
      throw new Error('fixture history pattern must be known');
    }
  }

  fingerprints() {
    return { source: this.source.fingerprint(), target: this.target.fingerprint() };
  }

  publicSchemaManifest() {
    const tables = JSON.parse(this.source.execute(`
      SELECT coalesce(json_agg(json_build_object(
        'name', relation.relname,
        'kind', relation.relkind,
        'columns', (SELECT json_agg(json_build_object(
          'name', attribute.attname,
          'type', format_type(attribute.atttypid, attribute.atttypmod),
          'nullable', NOT attribute.attnotnull,
          'identity', attribute.attidentity,
          'generated', attribute.attgenerated
        ) ORDER BY attribute.attnum)
          FROM pg_attribute attribute
          WHERE attribute.attrelid=relation.oid AND attribute.attnum>0 AND NOT attribute.attisdropped),
        'foreignKeys', (SELECT coalesce(json_agg(json_build_object(
          'name', constraint_row.conname,
          'columns', (SELECT json_agg(att.attname ORDER BY keys.ordinality)
            FROM unnest(constraint_row.conkey) WITH ORDINALITY AS keys(attnum, ordinality)
            JOIN pg_attribute att ON att.attrelid=relation.oid AND att.attnum=keys.attnum),
          'referencedSchema', (SELECT nspname FROM pg_namespace n
            JOIN pg_class referenced ON referenced.relnamespace=n.oid WHERE referenced.oid=constraint_row.confrelid),
          'referencedTable', (SELECT relname FROM pg_class WHERE oid=constraint_row.confrelid),
          'referencedColumns', (SELECT json_agg(att.attname ORDER BY keys.ordinality)
            FROM unnest(constraint_row.confkey) WITH ORDINALITY AS keys(attnum, ordinality)
            JOIN pg_attribute att ON att.attrelid=constraint_row.confrelid AND att.attnum=keys.attnum),
          'onDelete', constraint_row.confdeltype,
          'onUpdate', constraint_row.confupdtype,
          'match', constraint_row.confmatchtype,
          'deferrable', constraint_row.condeferrable,
          'initiallyDeferred', constraint_row.condeferred,
          'validated', constraint_row.convalidated
        ) ORDER BY constraint_row.conname), '[]'::json) FROM pg_constraint constraint_row
          WHERE constraint_row.conrelid=relation.oid AND constraint_row.contype='f')
      ) ORDER BY relation.relname), '[]'::json)
      FROM pg_class relation JOIN pg_namespace schema_row ON schema_row.oid=relation.relnamespace
      WHERE schema_row.nspname='public' AND relation.relkind IN ('r','p')
    `).stdout.trim());
    return {
      sourceTag: SOURCE_TAG,
      sourceCommit: SOURCE_COMMIT,
      origin: 'synthetic SQL migration replay; tagged worker schema only',
      tables,
    };
  }

  expectedCensus() {
    // Independently discover every real tenant_id-bearing relation, including support mailbox,
    // OIDC, alerts, flow/event, environment and history tables. Round-trip every scoped count.
    const tables = JSON.parse(this.source.execute(`
      SELECT coalesce(json_agg(table_name ORDER BY table_name), '[]'::json)
      FROM information_schema.columns
      WHERE table_schema='public' AND column_name='tenant_id'
    `).stdout.trim());
    const queries = tables.map((table) => 'SELECT ' + sqlQuote('public.' + table) +
      ' AS table_name, count(*) AS selected_rows FROM public.' + identifier(table) +
      ' WHERE tenant_id = ' + sqlQuote(SELECTED_ID));
    // Independently count the explicit ownership joins from tagged V202, including
    // tenantless children whose owner chain cannot be inferred from a tenant_id.
    const joined = [
      ['alert_delivery', 'alert_id', 'alert'],
      ['approval_step', 'approval_process_id', 'approval_process'],
      ['approval_step_instance', 'approval_instance_id', 'approval_instance'],
      ['bulk_job_result', 'bulk_job_id', 'bulk_job'],
      ['collection_version', 'collection_id', 'collection'],
      ['connected_app_token', 'connected_app_id', 'connected_app'],
      ['flow_step_log', 'execution_id', 'flow_execution'],
      ['flow_version', 'flow_id', 'flow'],
      ['job_execution_log', 'job_id', 'scheduled_job'],
      ['migration_step', 'migration_run_id', 'migration_run'],
      ['package_item', 'package_id', 'package'],
      ['record_type_picklist', 'record_type_id', 'record_type'],
      ['script_trigger', 'script_id', 'script'],
      ['password_history', 'user_id', 'platform_user'],
      ['user_credential', 'user_id', 'platform_user'],
      ['user_recovery_code', 'user_id', 'platform_user'],
      ['user_totp_secret', 'user_id', 'platform_user'],
    ];
    for (const [table, foreignKey, parent] of joined) {
      queries.push('SELECT ' + sqlQuote('public.' + table) + ', count(*) FROM public.' +
        identifier(table) + ' c JOIN public.' + identifier(parent) + ' p ON p.id = c.' +
        identifier(foreignKey) + ' WHERE p.tenant_id = ' + sqlQuote(SELECTED_ID));
    }
    queries.push("SELECT 'public.field_version', count(*) FROM field_version fv " +
      'JOIN collection_version cv ON cv.id=fv.collection_version_id ' +
      'JOIN collection c ON c.id=cv.collection_id WHERE c.tenant_id=' + sqlQuote(SELECTED_ID));
    queries.push('SELECT ' + sqlQuote(SELECTED_TENANT + '.fixture_records') + ', count(*) FROM ' +
      identifier(SELECTED_TENANT) + '.fixture_records');
    return JSON.parse(this.source.execute('SELECT json_object_agg(table_name, selected_rows) FROM (' +
      queries.join(' UNION ALL ') + ') census;').stdout.trim());
  }

  addFeatureRows() {
    // Real tagged source tables, entirely synthetic rows. No application workers run against
    // the fixture, so these data samples cannot deliver mail, send webhooks or charge.
    this.source.execute(`
      BEGIN;
      INSERT INTO mailbox (id, tenant_id, name, address, webhook_key, active) VALUES
        ('a2000000-0000-4000-8000-000000000001', '${SELECTED_ID}', 'Fixture inbox',
         'fixture-inbox@example.invalid', 'synthetic-selected-mailbox-key', false);
      INSERT INTO mailbox_thread (id, tenant_id, mailbox_id, requester_email) VALUES
        ('a2000000-0000-4000-8000-000000000002', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000001', 'fixture-requester@example.invalid');
      INSERT INTO mailbox_message (id, tenant_id, mailbox_id, thread_id, direction) VALUES
        ('a2000000-0000-4000-8000-000000000003', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000001',
         'a2000000-0000-4000-8000-000000000002', 'INBOUND');
      INSERT INTO mailbox_attachment (id, tenant_id, mailbox_id, message_id, filename, content_type) VALUES
        ('a2000000-0000-4000-8000-000000000004', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000001',
         'a2000000-0000-4000-8000-000000000003', 'fixture.txt', 'text/plain');
      INSERT INTO mailbox_inbound_event (id, tenant_id, mailbox_id, provider, payload_digest, status) VALUES
        ('a2000000-0000-4000-8000-000000000005', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000001',
         'GENERIC_HMAC', repeat('a', 64), 'ROUTED');
      INSERT INTO mailbox_escalation (id, tenant_id, mailbox_id, thread_id, clock, level) VALUES
        ('a2000000-0000-4000-8000-000000000006', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000001',
         'a2000000-0000-4000-8000-000000000002', 'FIRST_RESPONSE', 'WARN');
      INSERT INTO mailbox_escalation_delivery (id, tenant_id, escalation_id, recipient_user_id, channel, status) VALUES
        ('a2000000-0000-4000-8000-000000000007', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000006', '${A_USER}', 'email', 'SENT');
      INSERT INTO mailbox_escalation_contact (id, tenant_id, mailbox_id, level, user_id) VALUES
        ('a2000000-0000-4000-8000-000000000008', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000001', 'WARN', '${A_USER}');
      INSERT INTO mailbox_auto_reply_decision (id, tenant_id, mailbox_id, thread_id, message_id, outcome) VALUES
        ('a2000000-0000-4000-8000-000000000009', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000001',
         'a2000000-0000-4000-8000-000000000002', 'a2000000-0000-4000-8000-000000000003', 'VETOED');
      INSERT INTO oidc_provider (id, tenant_id, name, issuer, jwks_uri, active) VALUES
        ('a2000000-0000-4000-8000-000000000010', '${SELECTED_ID}', 'Fixture provider',
         'https://fixture.example.invalid', 'https://fixture.example.invalid/keys', false);
      INSERT INTO connected_app (id, tenant_id, name, client_id, client_secret_hash, created_by, active) VALUES
        ('a2000000-0000-4000-8000-000000000011', '${SELECTED_ID}', 'Fixture client', 'fixture-migration-client',
         '$2b$04$wveRMxj2Uyt7FRG/g7h9/uA1IHL0ur/J1Zoq9Y5lFbtcK959lE4ka', '${A_USER}', false);
      INSERT INTO user_api_token (id, tenant_id, user_id, name, token_prefix, token_hash, expires_at) VALUES
        ('a2000000-0000-4000-8000-000000000012', '${SELECTED_ID}', '${A_USER}', 'fixture-pat', 'klt_test', repeat('b',64), '2030-01-01');
      INSERT INTO email_log (id, tenant_id, recipient_email, subject, status) VALUES
        ('a2000000-0000-4000-8000-000000000013', '${SELECTED_ID}', 'fixture-member@example.invalid', 'Fixture', 'SENT');
      INSERT INTO email_suppression (id, tenant_id, email) VALUES
        ('a2000000-0000-4000-8000-000000000014', '${SELECTED_ID}', 'fixture-member@example.invalid');
      INSERT INTO flow (id, tenant_id, name, flow_type, definition, active) VALUES
        ('a2000000-0000-4000-8000-000000000015', '${SELECTED_ID}', 'Fixture flow', 'AUTOLAUNCHED', '{}', false);
      INSERT INTO flow_execution (id, tenant_id, flow_id, status) VALUES
        ('a2000000-0000-4000-8000-000000000016', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000015', 'COMPLETED');
      INSERT INTO environment (id, tenant_id, name, type) VALUES
        ('a2000000-0000-4000-8000-000000000017', '${SELECTED_ID}', 'Fixture environment', 'PRODUCTION');
      INSERT INTO record_version (id, tenant_id, collection_id, record_id, version_number, change_type, snapshot, changed_by) VALUES
        ('a2000000-0000-4000-8000-000000000018', '${SELECTED_ID}', 'a1000000-0000-4000-8000-000000000004',
         'a1000000-0000-4000-8000-000000000006', 1, 'CREATE', '{"label":"alpha"}', '${A_USER}');
      INSERT INTO watch_target (id, tenant_id, source, external_id, name) VALUES
        ('a2000000-0000-4000-8000-000000000019', '${SELECTED_ID}', 'fixture', 'fixture-target', 'Fixture target');
      INSERT INTO watch (id, tenant_id, member_id, target_id) VALUES
        ('a2000000-0000-4000-8000-000000000020', '${SELECTED_ID}', '${A_USER}', 'a2000000-0000-4000-8000-000000000019');
      INSERT INTO availability_state (tenant_id, target_id, slot_key, status, episode_id) VALUES
        ('${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000019', 'fixture-slot', 'OPEN', 'a2000000-0000-4000-8000-000000000021');
      INSERT INTO alert (id, tenant_id, watch_id, target_id, slot_key, episode_id) VALUES
        ('a2000000-0000-4000-8000-000000000022', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000020',
         'a2000000-0000-4000-8000-000000000019', 'fixture-slot', 'a2000000-0000-4000-8000-000000000021');
      INSERT INTO alert_delivery (id, alert_id, channel, status) VALUES
        ('a2000000-0000-4000-8000-000000000023', 'a2000000-0000-4000-8000-000000000022', 'email', 'SENT');
      INSERT INTO seo_page (id, tenant_id, target_id, slug, title) VALUES
        ('a2000000-0000-4000-8000-000000000024', '${SELECTED_ID}', 'a2000000-0000-4000-8000-000000000019', 'fixture-seo', 'Fixture page');
      INSERT INTO analytics_event (id, tenant_id, event_type, matched_target_id, member_id) VALUES
        ('a2000000-0000-4000-8000-000000000025', '${SELECTED_ID}', 'PAGE_VIEW', 'a2000000-0000-4000-8000-000000000019', '${A_USER}');
      COMMIT;
    `);
  }

  removeFeatureRows() {
    const order = ['analytics_event', 'seo_page', 'alert_delivery', 'alert', 'availability_state',
      'watch', 'watch_target', 'record_version', 'environment', 'flow_execution', 'flow',
      'email_suppression', 'email_log', 'user_api_token', 'connected_app', 'oidc_provider',
      'mailbox_auto_reply_decision', 'mailbox_escalation_contact', 'mailbox_escalation_delivery',
      'mailbox_escalation', 'mailbox_inbound_event', 'mailbox_attachment', 'mailbox_message',
      'mailbox_thread', 'mailbox'];
    const statements = order.map((table) => {
      const scope = table === 'alert_delivery'
        ? "alert_id = 'a2000000-0000-4000-8000-000000000022'"
        : 'tenant_id = ' + sqlQuote(SELECTED_ID);
      return 'DELETE FROM public.' + identifier(table) + ' WHERE ' + scope + ';';
    });
    this.source.execute(['BEGIN;', ...statements, 'COMMIT;'].join('\n'));
  }

  invoke(converter, command, { tenant = SELECTED_TENANT, tag = SOURCE_TAG, synthetic = true, artifact, artifactKeyFile } = {}) {
    // Only fixture loopback connections are supplied, never read ambient source/target DSNs.
    const args = [command, '--source-tag', tag, '--tenant', tenant];
    if (synthetic) args.push('--synthetic');
    if (artifact) args.push('--artifact', artifact);
    if (artifactKeyFile) args.push('--artifact-key-file', artifactKeyFile);
    return run(converter, args, {
      env: { PATH: process.env.PATH, KN_MIGRATION_SOURCE_DSN: this.sourceDsn, KN_MIGRATION_TARGET_DSN: this.targetDsn },
      allowFailure: true,
    });
  }

  readerCannotWrite() {
    const read = this.source.readerExecute('SELECT count(*) FROM public.platform_user;', this.readerPassword);
    assert.equal(read.status, 0, 'reader can read the legacy source');
    const write = this.source.readerExecute('BEGIN READ WRITE; UPDATE public.tenant SET name=name WHERE slug=' +
      sqlQuote(SELECTED_TENANT) + '; COMMIT;', this.readerPassword);
    assert.notEqual(write.status, 0, 'reader must lack write privileges even if it requests read-write');
    const create = this.source.readerExecute('BEGIN READ WRITE; CREATE TABLE public.fixture_write_attempt(id int); COMMIT;', this.readerPassword);
    assert.notEqual(create.status, 0, 'reader must lack create privileges');
  }

  populateTypedRecords() {
    const collection = 'a1000000-0000-4000-8000-000000000004';
    const anchor = 'a1000000-0000-4000-8000-000000000006';
    const other = 'a1000000-0000-4000-8000-000000000007';
    const empty = 'a1000000-0000-4000-8000-000000000008';
    this.source.execute(`
      BEGIN;
      UPDATE field SET required=true WHERE collection_id='${collection}' AND tenant_id='${SELECTED_ID}' AND name='label';
      INSERT INTO field (id,collection_id,name,type,column_name,tenant_id,reference_collection_id,reference_target,relationship_type) VALUES
        ('a1100000-0000-4000-8000-000000000001','${collection}','wide_number','LONG','wide_number','${SELECTED_ID}',NULL,NULL,NULL),
        ('a1100000-0000-4000-8000-000000000002','${collection}','ratio','PERCENT','ratio','${SELECTED_ID}',NULL,NULL,NULL),
        ('a1100000-0000-4000-8000-000000000003','${collection}','score','DOUBLE','score','${SELECTED_ID}',NULL,NULL,NULL),
        ('a1100000-0000-4000-8000-000000000004','${collection}','observed_on','DATE','observed_on','${SELECTED_ID}',NULL,NULL,NULL),
        ('a1100000-0000-4000-8000-000000000005','${collection}','observed_at','DATETIME','observed_at','${SELECTED_ID}',NULL,NULL,NULL),
        ('a1100000-0000-4000-8000-000000000006','${collection}','flag','BOOLEAN','flag','${SELECTED_ID}',NULL,NULL,NULL),
        ('a1100000-0000-4000-8000-000000000007','${collection}','parent_record','LOOKUP','parent_record','${SELECTED_ID}','${collection}','fixture_records','LOOKUP');
      ALTER TABLE "migration-alpha".fixture_records ADD COLUMN wide_number bigint,
        ADD COLUMN ratio numeric(8,4), ADD COLUMN score double precision,
        ADD COLUMN observed_on date, ADD COLUMN observed_at timestamp,
        ADD COLUMN flag boolean, ADD COLUMN parent_record varchar(36);
      UPDATE "migration-alpha".fixture_records SET wide_number=9007199254740993,
        ratio=-9999.9999,score=0.125,observed_on='2024-02-29',observed_at='2026-01-02 03:04:05.123456',
        flag=true,parent_record='${other}',created_at='2026-01-01 00:00:00.123456',
        updated_at='2026-01-02 00:00:00.654321' WHERE id='${anchor}';
      INSERT INTO "migration-alpha".fixture_records
        (id, created_by, updated_by, created_at, updated_at, label, wide_number, ratio, score, observed_on, observed_at, flag, parent_record)
      VALUES
        ('${other}',NULL,NULL,'2026-01-03 01:02:03.123456','2026-01-04 01:02:03.654321','beta',-9223372036854775808,12.3400,-2.5,'2026-01-03','2026-01-04 05:06:07.654321',false,'${anchor}'),
        ('${empty}',NULL,NULL,'2026-01-05','2026-01-05','nulls',NULL,NULL,NULL,NULL,NULL,NULL,NULL);
      COMMIT;
    `);
  }

  populateMultiCollections() {
    const original = 'a1000000-0000-4000-8000-000000000004';
    // Metadata IDs deliberately sort differently from physical table names. A repeated record
    // ID in different collections must acquire two distinct stable target identities.
    const related = 'a0000000-0000-4000-8000-000000000010';
    const empty = 'a0000000-0000-4000-8000-000000000011';
    const peer = 'b0000000-0000-4000-8000-000000000010';
    const alpha = 'a1000000-0000-4000-8000-000000000006';
    const beta = 'a1000000-0000-4000-8000-000000000007';
    const relatedBeta = 'a1000000-0000-4000-8000-000000000009';
    const peerRecord = 'b0000000-0000-4000-8000-000000000999';
    this.source.execute(`
      BEGIN;
      INSERT INTO collection (id,name,tenant_id) VALUES
        ('${related}','fixture_related','${SELECTED_ID}'),
        ('${empty}','fixture_empty','${SELECTED_ID}'),
        ('${peer}','fixture_related','${OTHER_ID}');
      INSERT INTO field (id,collection_id,name,type,column_name,tenant_id,reference_collection_id,reference_target,relationship_type) VALUES
        ('a1200000-0000-4000-8000-000000000001','${original}','related_record','LOOKUP','related_record','${SELECTED_ID}','${related}','fixture_related','LOOKUP'),
        ('a1200000-0000-4000-8000-000000000002','${related}','label','STRING','label','${SELECTED_ID}',NULL,NULL,NULL),
        ('a1200000-0000-4000-8000-000000000003','${related}','back_record','LOOKUP','back_record','${SELECTED_ID}','${original}','fixture_records','LOOKUP'),
        ('a1200000-0000-4000-8000-000000000004','${empty}','label','STRING','label','${SELECTED_ID}',NULL,NULL,NULL),
        ('b1200000-0000-4000-8000-000000000001','${peer}','label','STRING','label','${OTHER_ID}',NULL,NULL,NULL);
      ALTER TABLE "migration-alpha".fixture_records ADD COLUMN related_record varchar(36);
      UPDATE "migration-alpha".fixture_records SET related_record='${alpha}' WHERE id='${alpha}';
      UPDATE "migration-alpha".fixture_records SET related_record='${relatedBeta}' WHERE id='${beta}';
      CREATE TABLE "migration-alpha".fixture_related (
        id varchar(36) PRIMARY KEY, created_by varchar(36), updated_by varchar(36),
        created_at timestamp NOT NULL, updated_at timestamp NOT NULL, record_type_id varchar(36),
        label text, back_record varchar(36)
      );
      INSERT INTO "migration-alpha".fixture_related VALUES
        ('${alpha}',NULL,NULL,'2026-01-01','2026-01-02',NULL,'related-alpha','${alpha}'),
        ('${relatedBeta}',NULL,NULL,'2026-01-01','2026-01-02',NULL,'related-beta','${beta}');
      CREATE TABLE "migration-alpha".fixture_empty (
        id varchar(36) PRIMARY KEY, created_by varchar(36), updated_by varchar(36),
        created_at timestamp NOT NULL, updated_at timestamp NOT NULL, record_type_id varchar(36), label text
      );
      CREATE TABLE "migration-beta".fixture_related (LIKE "migration-alpha".fixture_empty INCLUDING ALL);
      INSERT INTO "migration-beta".fixture_related VALUES
        ('${peerRecord}',NULL,NULL,'2026-01-01','2026-01-02',NULL,'peer-related');
      GRANT SELECT ON "migration-alpha".fixture_related, "migration-alpha".fixture_empty, "migration-beta".fixture_related TO kn_migration_reader;
      COMMIT;
    `);
  }

  linkSandbox(enabled) {
    if (enabled) {
      this.source.execute(`
        BEGIN;
        UPDATE tenant SET parent_tenant_id='${SELECTED_ID}' WHERE id='${SANDBOX_ID}';
        INSERT INTO environment (id, tenant_id, name, type, sandbox_tenant_id)
          VALUES ('a3000000-0000-4000-8000-000000000001', '${SELECTED_ID}', 'Fixture linked sandbox', 'SANDBOX', '${SANDBOX_ID}');
        COMMIT;
      `);
    } else {
      this.source.execute(`
        BEGIN;
        DELETE FROM environment WHERE id='a3000000-0000-4000-8000-000000000001';
        UPDATE tenant SET parent_tenant_id='${OTHER_ID}' WHERE id='${SANDBOX_ID}';
        COMMIT;
      `);
    }
  }

  crossTenantManager(enabled) {
    this.source.execute('UPDATE platform_user SET manager_id=' + (enabled ? sqlQuote(B_USER) : 'NULL') +
      ' WHERE id=' + sqlQuote(A_USER) + ';');
  }
}
