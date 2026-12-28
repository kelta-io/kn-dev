// The data-only import into a configured, suspended tenant (kn-dev spec p7/03). The real
// converter reads a synthetic tagged source and writes into the database of kn-core's own
// process. Every name, address and credential here is made up.
import { before, after, test } from 'node:test';
import assert from 'node:assert/strict';
import { spawn, spawnSync } from 'node:child_process';
import { createHash, randomBytes } from 'node:crypto';
import { existsSync, mkdtempSync, rmSync, writeFileSync } from 'node:fs';
import { tmpdir } from 'node:os';
import { join } from 'node:path';
import { SourceFixture, SOURCE_TAG, SELECTED_ID, SELECTED_TENANT } from '../support/source-fixture.mjs';
import { DataTarget, Tenant, eventually } from '../support/data-target.mjs';

const MEMBER = 'a1000000-0000-4000-8000-000000000002';
const SECOND = 'a1000000-0000-4000-8000-000000000081';
const PROFILE = 'Fixture operator';
const PASSWORD = 'synthetic-migration-password';
const PASSWORD_HASH = '$2y$04$WzntZYjmI23kPwefZpxE0eiy8TcuJga1K3TgSq5W0eB1uZRc5Tv7a';
const TOKEN = 'klt_test012345678901234567890123456789012345';
const id = (kind, n) => `a4${kind}00000-0000-4000-8000-${String(n).padStart(12, '0')}`;
const [ORDERS, LINES, REGIONS] = [id(1, 1), id(1, 2), id(1, 3)];
const order = (n) => id(2, n);
const line = (n) => id(3, n);

let source;
let target;
let converter;
let work;
let key;
let runs = 0;

before(async () => {
  converter = process.env.KN_MIGRATION_CONVERTER;
  const reference = process.env.KN_MIGRATION_REFERENCE_REPO;
  const binary = process.env.KN_MIGRATION_TARGET_TEST_BINARY;
  for (const [name, path] of Object.entries({ converter, reference, binary })) {
    assert.ok(path && existsSync(path), 'missing test input: ' + name);
  }
  work = mkdtempSync(join(tmpdir(), 'kn-data-import-'));
  key = join(work, 'key');
  writeFileSync(key, randomBytes(32), { mode: 0o600 });
  source = new SourceFixture(reference, process.env.KN_MIGRATION_FIXTURE_POSTGRES_IMAGE);
  await source.start();
  sql(`
    UPDATE user_credential SET password_hash='${PASSWORD_HASH}' WHERE user_id='${MEMBER}';
    INSERT INTO platform_user (id,tenant_id,email,username,profile_id,status) SELECT
      '${SECOND}','${SELECTED_ID}','second-member@example.invalid','second-member',id,'ACTIVE'
      FROM profile WHERE tenant_id='${SELECTED_ID}' AND name='${PROFILE}';
    INSERT INTO user_api_token (id,tenant_id,user_id,name,token_prefix,token_hash,expires_at,created_at) VALUES
      ('${id(4, 1)}','${SELECTED_ID}','${MEMBER}','old token','klt_test',
       '${createHash('sha256').update(TOKEN).digest('hex')}','2037-01-01','2026-06-01');
    INSERT INTO email_suppression (id,tenant_id,email,reason,created_at,updated_at) VALUES
      ('${id(4, 2)}','${SELECTED_ID}','unsubscribed@example.invalid','BOUNCE','2026-02-01','2026-02-02');
    INSERT INTO collection (id,name,tenant_id) VALUES
      ('${ORDERS}','old_orders','${SELECTED_ID}'),('${LINES}','old_lines','${SELECTED_ID}'),
      ('${REGIONS}','old_regions','${SELECTED_ID}');
    INSERT INTO field (id,collection_id,name,type,column_name,tenant_id) VALUES
      ('${id(5, 1)}','${ORDERS}','order_number','STRING','order_number','${SELECTED_ID}'),
      ('${id(5, 2)}','${ORDERS}','customer','STRING','customer','${SELECTED_ID}'),
      ('${id(5, 3)}','${ORDERS}','region','STRING','region','${SELECTED_ID}'),
      ('${id(5, 4)}','${ORDERS}','previous','STRING','previous','${SELECTED_ID}'),
      ('${id(5, 5)}','${ORDERS}','status','STRING','status','${SELECTED_ID}'),
      ('${id(5, 6)}','${ORDERS}','settings','JSON','settings','${SELECTED_ID}'),
      ('${id(5, 7)}','${ORDERS}','legacy_code','STRING','legacy_code','${SELECTED_ID}'),
      ('${id(5, 8)}','${LINES}','order_id','STRING','order_id','${SELECTED_ID}'),
      ('${id(5, 9)}','${LINES}','label','STRING','label','${SELECTED_ID}'),
      ('${id(5, 10)}','${LINES}','amount','INTEGER','amount','${SELECTED_ID}'),
      ('${id(5, 11)}','${REGIONS}','code','STRING','code','${SELECTED_ID}');
    CREATE TABLE "migration-alpha".old_orders (
      id varchar(36) PRIMARY KEY, created_by varchar(36), updated_by varchar(36), created_at timestamp NOT NULL,
      updated_at timestamp NOT NULL, record_type_id varchar(36), order_number text, customer text,
      region text, previous text, status text, settings jsonb, legacy_code text);
    CREATE TABLE "migration-alpha".old_lines (
      id varchar(36) PRIMARY KEY, created_by varchar(36), updated_by varchar(36), created_at timestamp NOT NULL,
      updated_at timestamp NOT NULL, record_type_id varchar(36), order_id text, label text, amount integer);
    CREATE TABLE "migration-alpha".old_regions (
      id varchar(36) PRIMARY KEY, created_by varchar(36), updated_by varchar(36), created_at timestamp NOT NULL,
      updated_at timestamp NOT NULL, record_type_id varchar(36), code text);
    INSERT INTO "migration-alpha".old_regions VALUES
      ('${id(6, 1)}',NULL,NULL,'2026-01-01','2026-01-01',NULL,'NORTH');
    -- The first order names the second, which comes later: the link pass.
    INSERT INTO "migration-alpha".old_orders VALUES
      ('${order(1)}','${MEMBER}','${SECOND}','2026-01-02 03:04:05.123456','2026-01-05 06:07:08.654321',NULL,
       'A-1','${MEMBER}','${id(6, 1)}','${order(2)}','OPEN','{"options":{"priority":3}}','x1'),
      ('${order(2)}','${SECOND}','${SECOND}','2026-01-03','2026-01-03',NULL,
       'A-2 zanzibar','${SECOND}',NULL,NULL,'DONE',NULL,NULL);
    INSERT INTO "migration-alpha".old_lines VALUES
      ('${line(1)}','${MEMBER}',NULL,'2026-01-02','2026-01-02',NULL,'${order(1)}','first',5),
      ('${line(2)}','${MEMBER}',NULL,'2026-01-02','2026-01-02',NULL,'${order(1)}','second',7);
    GRANT SELECT ON ALL TABLES IN SCHEMA "migration-alpha" TO kn_migration_reader;
  `);
  target = await DataTarget.start(binary);
});

after(async () => {
  try {
    await target?.stop();
  } finally {
    source?.stop();
    if (work) rmSync(work, { recursive: true, force: true });
  }
});

function sql(text) { return source.source.execute(text).stdout.trim(); }

// The source is one fixture: a test that changes it undoes the change.
async function changed(change, undo, check) {
  sql(change);
  try { return await check(); } finally { sql(undo); }
}

function mapping(edit = () => {}) {
  const left = (reason) => ({ disposition: 'reconfigured', reason });
  const file = {
    version: 1,
    profiles: { [PROFILE]: 'Portal Member' },
    tables: {
      'collection:old_orders': {
        disposition: 'import', target: 'orders',
        fields: {
          number: { column: 'order_number' },
          customer: { ref: 'customer', table: 'public.platform_user' },
          region: { parent: 'region', table: 'collection:old_regions',
            value: { bind: 'regions', on: { code: { column: 'code' } } } },
          previous: { ref: 'previous', table: 'collection:old_orders' },
          state: { enum: 'status', values: { OPEN: 'open', DONE: 'closed' } },
          priority: { json: 'settings', path: ['options', 'priority'] },
        },
        dropped: { legacy_code: 'not used any more' },
      },
      'collection:old_lines': {
        disposition: 'import', target: 'lines',
        fields: {
          order: { ref: 'order_id', table: 'collection:old_orders' },
          label: { column: 'label' }, amount: { column: 'amount' },
        },
      },
      'collection:old_regions': {
        disposition: 'import', target: 'regions', bind: ['code'], fields: { code: { column: 'code' } },
      },
      'collection:fixture_records': { disposition: 'retired', reason: 'a trial', approvedBy: 'the data owner' },
      'public.email_suppression': {
        disposition: 'import', target: 'email-suppressions',
        fields: {
          address: { column: 'email' }, reason: { column: 'reason' },
        },
      },
      'public.profile': left('in the configuration tree'),
      'public.collection': left('in the configuration tree'),
      'public.field': left('in the configuration tree'),
    },
  };
  edit(file.tables, file);
  return file;
}

// One mapping with its artifact, against one tenant.
class Run {
  constructor(tenant, file) {
    const name = 'run-' + ++runs;
    this.tenant = tenant;
    this.mapping = join(work, name + '.json');
    this.artifact = join(work, name + '.knm');
    writeFileSync(this.mapping, JSON.stringify(file), { mode: 0o600 });
  }

  args(operation, extra = []) {
    return [operation, '--source-tag', SOURCE_TAG, '--tenant', SELECTED_TENANT, '--synthetic',
      '--mapping', this.mapping, '--artifact', this.artifact, '--artifact-key-file', key,
      '--target-tenant', this.tenant.slug, ...extra];
  }

  get env() {
    return { PATH: process.env.PATH, KN_MIGRATION_SOURCE_DSN: source.sourceDsn, KN_MIGRATION_TARGET_DSN: target.dsn };
  }

  // Runs the converter beside this process: the target answers meanwhile.
  async exec(operation, extra) {
    const child = this.spawn(operation, extra);
    let out = '';
    let err = '';
    child.stdout.on('data', (chunk) => { out += chunk; });
    child.stderr.on('data', (chunk) => { err += chunk; });
    const code = await new Promise((resolve) => child.on('close', resolve));
    assert.ok(out, 'the converter wrote no report: ' + err);
    const report = JSON.parse(out);
    assertReport(report);
    assert.equal(code === 0, report.blockers.length === 0);
    return report;
  }

  spawn(operation, extra) {
    return spawn(converter, this.args(operation, extra), { env: this.env, stdio: ['ignore', 'pipe', 'pipe'] });
  }

  async ok(operation, extra) {
    const report = await this.exec(operation, extra);
    assert.deepEqual(report.blockers, [], operation);
    return report;
  }

  async codes(operation, extra) { return codes(await this.exec(operation, extra)); }

  async planned() {
    if (!existsSync(this.artifact)) await this.ok('export');
    const report = await this.ok('plan');
    this.approval = ['--approval', report.dataImport.approval];
    return report;
  }

  async imported() {
    const report = await this.planned();
    await this.ok('import', this.approval);
    return report;
  }

  async verified() {
    const report = await this.imported();
    await this.ok('verify');
    return report;
  }
}

const codes = (report) => report.blockers.map((blocker) => blocker.code).sort();
const start = async (slug, edit, options) => {
  const tenant = await Tenant.configured(target, slug, options);
  // Every test imports the one source, whose access token only one tenant can hold.
  await target.execute('DELETE FROM personal_access_token');
  return new Run(tenant, mapping(edit));
};
const table = (report, rows, disposition = 'import') =>
  report.dataImport.tables.filter((t) => t.sourceRows === rows && t.disposition === disposition);

// R23: every report of every test holds counts, codes, digests and ids only.
const PRIVATE = ['old_orders', 'old_lines', 'order_number', 'legacy_code', 'orders', 'lines', 'regions', 'NORTH',
  'A-1', 'zanzibar', 'Portal Member', PROFILE, 'example.invalid', PASSWORD_HASH, TOKEN, MEMBER, SECOND,
  'data owner', 'configuration tree', 'reviewNote'];
let reports = 0;
function assertReport(report) {
  const text = JSON.stringify(report);
  for (const word of PRIVATE) assert.ok(!text.includes(word), 'a report holds ' + word + ': ' + text);
  assert.equal(report.migrationReady, false);
  reports += 1;
}

async function newId(tenant, email) {
  const [user] = await tenant.rows('platform_user', `email = '${email}'`);
  return user.id;
}
const list = async (tenant, collection, user) =>
  (await tenant.ok('GET', collection + '?page[size]=100', null, user)).data;
const byNumber = (orders, start) => orders.find((o) => o.attributes.number.startsWith(start));

test('data: a changed plan or configuration is refused on resume', async () => {
  const run = await start('import-changed');
  await run.imported();
  // The same command again finds a finished import and changes nothing.
  await run.ok('import', run.approval);
  const again = new Run(run.tenant, mapping((tables) => { tables['collection:old_orders'].fields.state.values.OPEN = 'new'; }));
  await again.ok('export');
  assert.deepEqual(await again.codes('plan'), ['PLAN_CHANGED']);
  assert.deepEqual(await again.codes('import', run.approval), ['PLAN_CHANGED']);
  // The artifact belongs to one mapping.
  again.artifact = run.artifact;
  assert.deepEqual(await again.codes('plan'), ['MAPPING_CHANGED']);
  await target.execute(`UPDATE field SET required = true WHERE tenant_id = '${run.tenant.id}' AND name = 'reviewNote'`);
  assert.ok((await run.codes('import', run.approval)).length > 0);
  await target.execute(`UPDATE field SET required = false, description = 'x' WHERE tenant_id = '${run.tenant.id}' AND name = 'reviewNote'`);
  assert.deepEqual(await run.codes('import', run.approval), ['TARGET_CHANGED']);
  assert.deepEqual(await run.codes('verify'), ['TARGET_CHANGED']);
});

test('data: only a suspended tenant is accepted', async () => {
  const run = await start('import-active', undefined, { suspend: false });
  await run.ok('export');
  assert.deepEqual(await run.codes('plan'), ['TARGET_NOT_SUSPENDED']);
  await run.tenant.suspend();
  await run.planned();
  assert.equal((await run.tenant.status('ACTIVE')).status, 200, 'nothing is claimed yet');
  assert.deepEqual(await run.codes('import', run.approval), ['TARGET_NOT_SUSPENDED']);
  assert.deepEqual(await run.codes('verify'), ['TARGET_NOT_SUSPENDED']);
  assert.deepEqual(await list(run.tenant, 'orders'), []);
  assert.equal(await run.tenant.count('platform_user'), 1);
});

test('data: queued work blocks the import', async () => {
  const run = await start('import-queued', undefined, { before: async (tenant) => {
    const flow = await tenant.create('flows', { name: 'waits', displayName: 'waits', active: true,
      trigger: { type: 'manual', config: {} },
      definition: { startAt: 'Wait', states: { Wait: { type: 'wait', seconds: 86000, next: 'Done' }, Done: { type: 'succeed' } } } });
    await tenant.ok('POST', 'flow-runs', { data: { type: 'flow-runs', attributes: { input: {} },
      relationships: { flow: { data: { type: 'flows', id: flow } } } } });
    await eventually('the run waits', () => tenant.count('flow_run', "status = 'WAITING'"));
    assert.equal((await tenant.status('SUSPENDED')).status, 200);
  }, suspend: false });
  await run.planned();
  assert.deepEqual(await run.codes('import', run.approval), ['TARGET_NOT_QUIET']);
  assert.equal(await run.tenant.count('platform_user'), 1);
});

test('data: a target collection with rows is refused', async () => {
  let existing;
  const run = await start('import-filled', undefined, { before: async (tenant) => {
    existing = await tenant.create('orders', { number: 'live' });
    await eventually('the flow ran', () => tenant.count('flow_run', "status = 'SUCCEEDED'"));
  } });
  await run.planned();
  assert.deepEqual(await run.codes('import', run.approval), ['TARGET_NOT_EMPTY']);
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  const rows = await list(run.tenant, 'orders');
  assert.deepEqual(rows.map((row) => row.id), [existing]);
});

test('data: every source table with rows needs a disposition', async () => {
  const run = await start('import-census', (tables) => { delete tables['collection:fixture_records']; });
  const refused = await run.exec('export');
  assert.deepEqual(codes(refused), ['UNMAPPED_SOURCE']);
  assert.equal(refused.blockers.length, 1);
  assert.ok(!existsSync(run.artifact), 'a refused export leaves no artifact');
  // `retired` names who approved it.
  const unapproved = new Run(run.tenant, mapping((tables) => { delete tables['collection:fixture_records'].approvedBy; }));
  assert.deepEqual(await unapproved.codes('export'), ['MAPPING_INVALID']);
  const report = await new Run(run.tenant, mapping()).planned();
  assert.equal(table(report, 1, 'retired').length, 1);
  assert.equal(report.dataImport.tables.filter((t) => t.disposition === 'reconfigured').length, 3);
});

test('data: an unmapped column with a value is refused', async () => {
  const run = await start('import-column', (tables) => { delete tables['collection:old_orders'].dropped; });
  await run.ok('export');
  const report = await run.exec('plan');
  assert.deepEqual(codes(report), ['UNMAPPED_COLUMN']);
  assert.deepEqual([report.blockers[0].rows, report.blockers[0].firstRow], [1, 1]);
  // R8: a required target field needs a source.
  const required = new Run(run.tenant, mapping((tables) => { delete tables['collection:old_orders'].fields.number; }));
  await required.ok('export');
  assert.ok((await required.codes('plan')).includes('REQUIRED_FIELD_UNMAPPED'));
});

test('data: skipped rows are counted and a child follows only when told to', async () => {
  const skip = (tables) => {
    tables['collection:old_orders'].skip = [{ column: 'status', equals: 'OPEN', reason: 'never sent' }];
  };
  const run = await start('import-skipped', skip);
  await run.ok('export');
  const refused = await run.exec('plan');
  assert.deepEqual(codes(refused), ['REFERENCE_NOT_IMPORTED']);
  assert.equal(refused.blockers[0].rows, 2);
  const following = new Run(run.tenant, mapping((tables) => {
    skip(tables);
    tables['collection:old_lines'].onSkipped = 'skip';
  }));
  const report = await following.verified();
  const [orders, lines] = table(report, 2);
  assert.deepEqual([orders, lines].map((t) => [t.imported, t.skipped, t.skippedWithParent]).sort(), [[0, 2, 2], [1, 1, 0]]);
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  assert.deepEqual((await list(run.tenant, 'orders')).map((o) => o.attributes.number), ['A-2 zanzibar']);
  assert.deepEqual(await list(run.tenant, 'lines'), []);
});

test('data: binding needs exactly one match', async () => {
  const run = await start('import-bound');
  await changed(`UPDATE "migration-alpha".old_regions SET code='SOUTH'`, `UPDATE "migration-alpha".old_regions SET code='NORTH'`,
    async () => {
      await run.ok('export');
      const found = await run.codes('plan');
      assert.ok(found.length > 0 && found.every((code) => code === 'BIND_NO_MATCH'), String(found));
    });
  // A field that is not unique could match more than one row.
  const loose = new Run(run.tenant, mapping((tables) => {
    tables['collection:old_regions'] = { disposition: 'import', target: 'regions', bind: ['name'],
      fields: { name: { column: 'code' } } };
  }));
  await loose.ok('export');
  assert.ok((await loose.codes('plan')).includes('BIND_NOT_UNIQUE'));
  const report = await new Run(run.tenant, mapping()).verified();
  assert.equal(table(report, 1).filter((t) => t.bound === 1 && t.imported === 0).length, 1);
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  assert.deepEqual((await list(run.tenant, 'regions')).map((r) => r.id), [run.tenant.region]);
  const first = byNumber(await list(run.tenant, 'orders'), 'A-1');
  assert.equal(first.relationships.region.data.id, run.tenant.region);
});

test('data: an existing user blocks', async () => {
  const run = await start('import-user', undefined, { before: async (tenant) => {
    const [profile] = await tenant.rows('profile', "name = 'Portal Member'");
    await tenant.create('users', { email: 'Second-Member@example.invalid', firstName: 'A', lastName: 'B', profileId: profile.id });
  } });
  await run.ok('export');
  assert.deepEqual(await run.codes('plan'), ['EXISTING_USER']);
});

test('data: references are rewritten and a dangling one blocks', async () => {
  const run = await start('import-references');
  await run.verified();
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  const orders = await list(run.tenant, 'orders');
  const [first, second] = [byNumber(orders, 'A-1'), byNumber(orders, 'A-2')];
  assert.equal(first.relationships.previous.data.id, second.id, 'a reference to a later row');
  assert.equal(first.relationships.customer.data.id, await newId(run.tenant, 'migration-alpha@example.invalid'));
  for (const row of [first, second]) assert.ok(![order(1), order(2)].includes(row.id), 'ids are new');
  for (const row of await list(run.tenant, 'lines')) assert.equal(row.relationships.order.data.id, first.id);
  await changed(`UPDATE "migration-alpha".old_orders SET previous='${order(99)}' WHERE id='${order(2)}'`,
    `UPDATE "migration-alpha".old_orders SET previous=NULL WHERE id='${order(2)}'`, async () => {
      const dangling = await start('import-dangling');
      await dangling.ok('export');
      assert.deepEqual(await dangling.codes('plan'), ['REFERENCE_NOT_IMPORTED']);
      const nulled = new Run(dangling.tenant, mapping((tables) => {
        tables['collection:old_orders'].fields.previous.onMissing = null;
      }));
      const report = await nulled.verified();
      assert.deepEqual(report.dataImport.tables.flatMap((t) => t.referencesMissing.map((f) => f.count)), [1]);
    });
});

test('data: a table without an id is named by its primary key', async () => {
  const slot = (key, change) => `('${SELECTED_ID}','${id(8, 1)}','${key}','OPEN','2026-04-01','${change}')`;
  await changed(`INSERT INTO availability_state (tenant_id,target_id,slot_key,status,last_seen_at,last_change_at) VALUES
      ${slot('one', '2026-04-01')},${slot('two', '2026-04-02')}`,
  'DELETE FROM availability_state', async () => {
    // Its target is a collection of the tenant with a dash in its name.
    const run = await start('import-keyed', (tables) => {
      tables['public.availability_state'] = { disposition: 'import', target: 'slot-notes',
        fields: { slot: { column: 'slot_key' }, state: { enum: 'status', values: { OPEN: 'open' } } },
        dropped: { target_id: 'no field', last_seen_at: 'no field', last_change_at: 'no field' } };
    }, { before: (tenant) => tenant.ok('POST', 'collection-definitions', { data: { type: 'collection-definitions',
      attributes: { name: 'slot-notes', displayName: 'slot-notes', displayField: 'slot',
        fields: [{ name: 'slot', type: 'STRING', required: true }, { name: 'state', type: 'STRING' }] } } }) });
    const report = await run.verified();
    assert.deepEqual(report.dataImport.tables.filter((t) => t.withoutDates === 2).map((t) => t.imported), [2]);
    assert.equal((await run.tenant.status('ACTIVE')).status, 200);
    const rows = await list(run.tenant, 'slot-notes');
    assert.deepEqual(rows.map((r) => r.attributes.slot + ' ' + r.attributes.state).sort(),
      ['one open', 'two open']);
  });
});

test('data: a guest’s row stays without an owner, a lost author blocks', async () => {
  const author = (value) => `UPDATE "migration-alpha".old_orders SET created_by='${value}' WHERE id='${order(2)}'`;
  await changed(author(id(9, 9)), author(SECOND), async () => {
    const run = await start('import-lost');
    await run.ok('export');
    assert.deepEqual(await run.codes('plan'), ['OWNER_MISSING']);
  });
  await changed(author('00000000-0000-0000-0000-000000000000'), author(SECOND), async () => {
    const run = await start('import-guest');
    const report = await run.verified();
    assert.deepEqual(report.dataImport.tables.filter((t) => t.withoutAuthor > 0).map((t) => t.withoutAuthor), [1]);
    assert.equal((await run.tenant.status('ACTIVE')).status, 200);
    const [row] = await run.tenant.rows('legacy_migration_run');
    assert.equal(row.stage, 'VERIFIED');
  });
});

test('data: a member still owns their old rows after the import', async () => {
  const run = await start('import-owner');
  await run.verified();
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  const member = await newId(run.tenant, 'migration-alpha@example.invalid');
  const second = await newId(run.tenant, 'second-member@example.invalid');
  assert.equal(await target.send({ op: 'password', slug: run.tenant.slug, email: 'migration-alpha@example.invalid', password: PASSWORD }), true);
  const own = await eventually('the member reads', async () => {
    const answer = await run.tenant.call('GET', 'orders', null, member);
    return answer.status === 200 && answer.body.data;
  });
  assert.deepEqual(own.map((row) => row.attributes.number), ['A-1'], 'only their own order');
  const [row] = own;
  assert.equal(Date.parse(row.attributes.createdAt), Date.parse('2026-01-02T03:04:05.123Z'));
  assert.equal(Date.parse(row.attributes.updatedAt), Date.parse('2026-01-05T06:07:08.654Z'));
  await run.tenant.ok('PATCH', 'orders/' + row.id, run.tenant.resource('orders', { state: 'reopened' }, row.id), member);
  const others = byNumber(await list(run.tenant, 'orders'), 'A-2');
  const refused = await run.tenant.call('PATCH', 'orders/' + others.id,
    run.tenant.resource('orders', { state: 'x' }, others.id), member);
  assert.ok([403, 404].includes(refused.status), 'another member’s order');
  assert.ok(second);
});

test('data: an import starts no flow and delivers no module event', async () => {
  const run = await start('import-silent');
  await run.verified();
  // Module subscriptions, webhooks, notifications and record flows are all fed by this stream.
  const events = () => target.send({ op: 'events', slug: run.tenant.slug });
  const imported = (subject) => /\.(orders|lines|email-suppressions)$/.test(subject);
  assert.equal(await run.tenant.count('outbox'), 0);
  assert.deepEqual((await events()).filter(imported), []);
  assert.equal(await run.tenant.count('flow_run'), 0);
  assert.equal(await run.tenant.count('job_queue'), 0);
  // The same configuration does react to a live row.
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  await run.tenant.create('orders', { number: 'live' });
  await eventually('a live order starts the flow', () => run.tenant.count('flow_run'));
  assert.equal((await events()).filter(imported).length, 1);
  assert.equal(await run.tenant.count('flow_run'), 1, 'and only the live one');
});

test('data: imported rows are found by search and counted by rollups', async () => {
  const run = await start('import-derived');
  await run.verified();
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  const orders = await list(run.tenant, 'orders');
  assert.equal(Number(byNumber(orders, 'A-1').attributes.total), 12);
  const found = await run.tenant.ok('GET', '_search?filter[text]=zanzibar');
  assert.ok(JSON.stringify(found.data).includes(byNumber(orders, 'A-2').id), JSON.stringify(found));
});

test('data: an old password and an old access token still work', async () => {
  const run = await start('import-credentials');
  const report = await run.verified();
  assert.equal(report.identityProjection.users, 2);
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  const sign = (password) => target.send({ op: 'password', slug: run.tenant.slug, email: 'migration-alpha@example.invalid', password });
  assert.equal(await sign(PASSWORD), true);
  assert.equal(await sign('another-password'), false);
  const found = await target.send({ op: 'token', slug: run.tenant.slug, token: TOKEN });
  assert.equal(found.status, 200, JSON.stringify(found));
  const member = await newId(run.tenant, 'migration-alpha@example.invalid');
  assert.equal(found.body.userId, member);
  // R16: the member has the bound profile, and nothing else.
  const [user] = await run.tenant.rows('platform_user', `id = '${member}'`);
  const [profile] = await run.tenant.rows('profile', "name = 'Portal Member'");
  assert.equal(user.profile_id, profile.id);
  assert.deepEqual(report.dataImport.profiles.map((p) => [p.targetProfile, p.users]), [[profile.id, 2]]);
  assert.equal(await run.tenant.count('profile_system_permission', `profile_id = '${profile.id}'`), 1);
});

test('data: an unbound profile with users blocks', async () => {
  const run = await start('import-unbound', (_, file) => { file.profiles = {}; });
  await run.ok('export');
  assert.deepEqual(await run.codes('plan'), ['PROFILE_UNBOUND']);
  const missing = new Run(run.tenant, mapping((_, file) => { file.profiles[PROFILE] = 'No such profile'; }));
  await missing.ok('export');
  assert.deepEqual(await missing.codes('plan'), ['PROFILE_TARGET_MISSING']);
});

test('data: a killed import resumes without duplicates', async () => {
  await changed(`INSERT INTO "migration-alpha".old_orders SELECT '${id(7, 0).slice(0, 24)}'||lpad(n::text,12,'0'),
      '${MEMBER}','${MEMBER}','2026-03-01'::timestamp+n*interval '1 second','2026-03-02',NULL,'B-'||n,NULL,NULL,NULL,'OPEN',NULL,NULL
      FROM generate_series(1,1300) n`,
  `DELETE FROM "migration-alpha".old_orders WHERE order_number LIKE 'B-%'`, async () => {
    const run = await start('import-killed');
    await run.planned();
    const place = async () => (await run.tenant.rows('legacy_migration_run'))[0];
    const child = run.spawn('import', run.approval);
    const ended = new Promise((resolve) => child.on('close', (code, signal) => resolve(signal)));
    await eventually('some batches are in', async () => (await place())?.import_cursor > 0);
    child.kill('SIGKILL');
    assert.equal(await ended, 'SIGKILL');
    const stopped = await place();
    assert.equal(stopped.import_phase, 'ROWS', 'it was killed among the batches');
    const receipts = () => run.tenant.count('legacy_migration_identity', "source_resource = 'record'");
    const before = await receipts();
    assert.ok(before > 0 && before < 1300, 'part of the rows: ' + before);
    assert.deepEqual(await run.codes('verify'), ['IMPORT_NOT_FINISHED']);
    // R5 in the middle of a run: a changed configuration stops it, the old one lets it go on.
    const describe = (text) => target.execute(`UPDATE collection SET description = ${text} WHERE tenant_id = '${run.tenant.id}' AND name = 'orders'`);
    await describe("'changed'");
    assert.deepEqual(await run.codes('import', run.approval), ['TARGET_CHANGED']);
    assert.equal(await receipts(), before);
    await describe('NULL');
    await run.ok('import', run.approval);
    await run.ok('verify');
    assert.equal(await receipts(), 1300 + 2 + 2 + 1);
    assert.equal((await run.tenant.status('ACTIVE')).status, 200);
    const counted = await run.tenant.ok('GET', 'orders?page[size]=1');
    assert.equal(counted.meta.total ?? counted.meta.page?.total ?? counted.meta.totalCount, 1302, JSON.stringify(counted.meta));
  });
});

test('data: verify finds one changed value, author or date', async () => {
  const run = await start('import-verified');
  await run.imported();
  const [{ relation }] = await target.sql(`SELECT c.oid::regclass::text AS relation FROM pg_class c
    WHERE c.relkind = 'r' AND c.relnamespace::regnamespace::text = (SELECT quote_ident(data_schema) FROM tenant WHERE id = '${run.tenant.id}')
      AND EXISTS (SELECT 1 FROM pg_attribute a WHERE a.attrelid = c.oid AND a.attname = 'review_note')`);
  const [row] = await target.sql(`SELECT id FROM ${relation} WHERE tenant_id = '${run.tenant.id}' AND number = 'A-1'`);
  const second = await newId(run.tenant, 'second-member@example.invalid');
  for (const [column, value] of [['number', "'A-3'"], ['created_by', `'${second}'`],
    ['created_at', "created_at + interval '1 microsecond'"], ['updated_at', "updated_at - interval '1 second'"],
    ['review_note', "'filled'"]]) {
    await target.execute(`CREATE TABLE kept AS SELECT ${column} AS v FROM ${relation} WHERE id = '${row.id}'`);
    await target.execute(`UPDATE ${relation} SET ${column} = ${value} WHERE id = '${row.id}'`);
    const report = await run.exec('verify');
    assert.deepEqual(report.blockers.map((b) => [b.code, b.rows]), [['TARGET_DIFFERS', 1]], column);
    await target.execute(`UPDATE ${relation} SET ${column} = (SELECT v FROM kept) WHERE id = '${row.id}'`);
    await target.execute('DROP TABLE kept');
  }
  // A row too many is a difference too.
  await target.execute(`INSERT INTO ${relation} SELECT (jsonb_populate_record(t, jsonb_build_object('id', gen_random_uuid(), 'number', 'extra'))).*
    FROM ${relation} t WHERE id = '${row.id}'`);
  assert.deepEqual(await run.codes('verify'), ['TARGET_DIFFERS']);
  await target.execute(`DELETE FROM ${relation} WHERE number = 'extra' AND tenant_id = '${run.tenant.id}'`);
  await run.ok('verify');
});

test('data: an unverified tenant cannot be reactivated', async () => {
  const run = await start('import-unverified');
  await run.imported();
  const refused = await run.tenant.status('ACTIVE');
  assert.deepEqual([refused.status, refused.body.errors[0].code], [409, 'IMPORT_IN_PROGRESS']);
  await run.ok('verify');
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
});

test('data: an abandoned tenant can only be decommissioned', async () => {
  // The new tenant exists first: `start` clears the tokens.
  const next = await start('import-after-abandon');
  const run = await start('import-abandoned');
  assert.deepEqual(await run.codes('abandon'), ['RUN_NOT_ABANDONABLE'], 'nothing is claimed');
  await run.imported();
  await next.planned();
  assert.deepEqual(await next.codes('import', next.approval), ['ACCESS_TOKEN_EXISTS']);
  await run.ok('abandon');
  await next.ok('import', next.approval);
  assert.deepEqual(await run.codes('import', run.approval), ['RUN_ABANDONED']);
  assert.deepEqual(await run.codes('verify'), ['RUN_ABANDONED']);
  const refused = await run.tenant.status('ACTIVE');
  assert.deepEqual([refused.status, refused.body.errors[0].code], [409, 'IMPORT_IN_PROGRESS']);
  assert.equal((await run.tenant.status('DECOMMISSIONED')).status, 200);
});

test('data: the plan report lists unmapped target fields', async () => {
  const run = await start('import-fields');
  const report = await run.planned();
  const [{ id: field }] = await run.tenant.rows('field', "name = 'reviewNote'");
  assert.deepEqual(report.dataImport.tables.flatMap((t) => t.fieldsLeftEmpty), [field]);
  // Every value an `enum` changes, by its entry: OPEN and DONE.
  assert.deepEqual(report.dataImport.tables.flatMap((t) => t.valuesChanged.map((v) => v.count)).sort(), [1, 1]);
});

test('data: a suppressed address stays suppressed', async () => {
  const run = await start('import-suppressed');
  // No other system collection takes rows.
  for (const name of ['user-entitlements', 'users']) {
    const other = new Run(run.tenant, mapping((tables) => { tables['public.email_suppression'].target = name; }));
    await other.ok('export');
    assert.deepEqual(await other.codes('plan'), ['TARGET_NOT_ALLOWED'], name);
  }
  await run.verified();
  assert.equal((await run.tenant.status('ACTIVE')).status, 200);
  const rows = await list(run.tenant, 'email-suppressions');
  assert.deepEqual(rows.map((r) => [r.attributes.address, r.attributes.reason]), [['unsubscribed@example.invalid', 'BOUNCE']]);
});

test('data: reports hold no names or values', async () => {
  // Every report above went through `assertReport`; so do the refusals that see a value.
  const run = await start('import-private');
  await changed(`UPDATE "migration-alpha".old_orders SET status='zanzibar' WHERE id='${order(1)}'`,
    `UPDATE "migration-alpha".old_orders SET status='OPEN' WHERE id='${order(1)}'`, async () => {
      await run.ok('export');
      assert.deepEqual(await run.codes('plan'), ['ENUM_VALUE_UNLISTED']);
    });
  const seen = reports;
  assert.ok(seen > 1);
  // Nor does the command line print anything else.
  const bare = spawnSync(converter, run.args('import', ['--approval', 'x']), { env: run.env, encoding: 'utf8' });
  assert.equal(bare.stderr, '');
  for (const word of PRIVATE) assert.ok(!bare.stdout.includes(word));
});
