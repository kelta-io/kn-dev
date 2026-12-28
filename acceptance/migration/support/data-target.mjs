// The configured target: kn-core's own test process (the core service as `serve` wires it, on a
// disposable database with every kn migration), driven with one JSON command per line. The
// converter runs against the same database as the real binary.
import assert from 'node:assert/strict';
import { spawn } from 'node:child_process';
import { appendFileSync } from 'node:fs';
import { connect, createServer } from 'node:net';
import { createInterface } from 'node:readline';
import { setTimeout as sleep } from 'node:timers/promises';
import { assertOfficialTargetFixture } from './target-fixture.mjs';

const TEST = 'authz_it::data_import::phase7_data_import_target';
const MARK = '@@kn-target ';
const REFERENCES = { collectionId: 'collections', profileId: 'profiles' };

// The converter takes a synthetic target on loopback only, and a CI runner's database is on its
// Docker network's gateway. So the converter always goes through a loopback port of this process.
async function onLoopback(dsn) {
  const url = new URL(dsn);
  const { hostname, port } = url;
  const sockets = new Set();
  const server = createServer((near) => {
    const far = connect(Number(port), hostname);
    for (const [socket, other] of [[near, far], [far, near]]) {
      sockets.add(socket);
      socket.on('error', () => other.destroy());
      socket.on('close', () => { sockets.delete(socket); other.destroy(); });
    }
    near.pipe(far).pipe(near);
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  url.hostname = '127.0.0.1';
  url.port = String(server.address().port);
  const close = () => {
    server.close();
    for (const socket of sockets) socket.destroy();
  };
  return { dsn: url.href, close };
}

export class DataTarget {
  static async start(binary) {
    assertOfficialTargetFixture();
    const target = new DataTarget();
    target.answers = [];
    target.waiting = [];
    target.log = '';
    target.child = spawn(binary, ['--exact', TEST, '--include-ignored', '--nocapture'], {
      stdio: ['pipe', 'pipe', 'pipe'], env: process.env,
    });
    const keep = (text) => {
      target.log = (target.log + text + '\n').slice(-20000);
      // The whole log, for a failure no assertion explains.
      if (process.env.KN_MIGRATION_TARGET_LOG) appendFileSync(process.env.KN_MIGRATION_TARGET_LOG, text + '\n');
    };
    target.child.stderr.on('data', (chunk) => keep(String(chunk)));
    createInterface({ input: target.child.stdout }).on('line', (line) => {
      const at = line.indexOf(MARK);
      if (at < 0) return keep(line);
      const answer = JSON.parse(line.slice(at + MARK.length));
      const next = target.waiting.shift();
      if (next) next.resolve(answer); else target.answers.push(answer);
    });
    target.exited = new Promise((resolve) => target.child.on('exit', (code) => {
      target.code = code ?? -1;
      for (const next of target.waiting.splice(0)) next.reject(new Error('the target ended: ' + target.log));
      resolve(target.code);
    }));
    const ready = await target.answer();
    assert.equal(ready.ready, true);
    target.forward = await onLoopback(ready.dsn);
    target.dsn = target.forward.dsn;
    return target;
  }

  answer() {
    if (this.answers.length) return Promise.resolve(this.answers.shift());
    assert.equal(this.code, undefined, 'the target ended: ' + this.log);
    return new Promise((resolve, reject) => this.waiting.push({ resolve, reject }));
  }

  send(command) {
    const answer = this.answer();
    this.child.stdin.write(JSON.stringify(command) + '\n');
    return answer;
  }

  sql(sql) { return this.send({ op: 'sql', sql }); }
  execute(sql) { return this.send({ op: 'execute', sql }); }

  // Ends the process and proves that its own assertions passed.
  async stop() {
    this.forward?.close();
    this.child.stdin.end();
    const code = await this.exited;
    assert.equal(code, 0, 'the target failed: ' + this.log);
  }
}

export async function eventually(what, check, seconds = 60) {
  const end = Date.now() + seconds * 1000;
  let last;
  while (Date.now() < end) {
    last = await check();
    if (last) return last;
    await sleep(100);
  }
  assert.fail((typeof what === 'function' ? what() : what) + ' did not happen within ' + seconds + ' s');
}

// One configured tenant: made, configured, filled with what a mapping binds to, and suspended,
// all through the ordinary API.
export class Tenant {
  constructor(target, slug) {
    this.target = target;
    this.slug = slug;
  }

  static async configured(target, slug, { suspend = true, before } = {}) {
    const tenant = new Tenant(target, slug);
    Object.assign(tenant, await target.send({ op: 'tenant', slug }));
    const define = (name, displayField, fields) => tenant.ok('POST', 'collection-definitions', {
      data: { type: 'collection-definitions', attributes: { name, displayName: name, displayField, fields } },
    });
    await define('regions', 'name', [
      { name: 'code', type: 'STRING', required: true, unique: true }, { name: 'name', type: 'STRING' }]);
    await define('orders', 'number', [
      { name: 'number', type: 'STRING', required: true },
      { name: 'customer', type: 'LOOKUP', reference: { collection: 'users' } },
      { name: 'region', type: 'LOOKUP', reference: { collection: 'regions' } },
      { name: 'previous', type: 'LOOKUP', reference: { collection: 'orders' } },
      { name: 'state', type: 'STRING' }, { name: 'priority', type: 'INTEGER' },
      { name: 'reviewNote', type: 'STRING' }]);
    await define('lines', 'label', [
      { name: 'order', type: 'MASTER_DETAIL', required: true, reference: { collection: 'orders' } },
      { name: 'label', type: 'STRING' }, { name: 'amount', type: 'INTEGER' }]);
    const [orders] = await tenant.rows('collection', "name = 'orders'");
    await tenant.ok('PATCH', 'collections/' + orders.id, tenant.resource('collections',
      { ownerField: 'createdBy', ownerScope: 'ALL' }, orders.id));
    await tenant.create('fields', { collectionId: orders.id, name: 'total', fieldType: 'ROLLUP_SUMMARY',
      rollup: { childCollection: 'lines', relationshipField: 'order', function: 'SUM', field: 'amount' } });
    const profile = await tenant.create('profiles', { name: 'Portal Member' });
    await tenant.create('profile-system-permissions', { profileId: profile, permissionName: 'API_ACCESS' });
    for (const name of ['orders', 'lines']) {
      const [{ id }] = await tenant.rows('collection', "name = '" + name + "'");
      await tenant.create('profile-object-permissions',
        { profileId: profile, collectionId: id, canCreate: true, canRead: true, canEdit: true });
    }
    // Starts a run for every order anyone creates.
    await tenant.create('flows', { name: 'on-order', displayName: 'on-order', active: true, runAs: 'admin@' + slug + '.example.com',
      trigger: { type: 'record', config: { collection: 'orders', changeTypes: ['CREATED'] } },
      definition: { startAt: 'Done', states: { Done: { type: 'succeed' } } } });
    tenant.region = await tenant.create('regions', { code: 'NORTH', name: 'North' });
    await before?.(tenant);
    if (suspend) await tenant.suspend();
    return tenant;
  }

  // An attribute whose name is a key of REFERENCES goes out as the relationship it is.
  resource(type, values, id) {
    const attributes = {};
    const relationships = {};
    for (const [name, value] of Object.entries(values)) {
      if (REFERENCES[name]) relationships[name] = { data: { type: REFERENCES[name], id: value } };
      else attributes[name] = value;
    }
    return { data: { type, ...(id && { id }), attributes, relationships } };
  }

  // `user` is a user id; without one the tenant's first admin calls.
  call(method, path, body, user) {
    return this.target.send({ op: 'call', slug: this.slug, method, path, body, user });
  }

  async ok(method, path, body, user) {
    const answer = await this.call(method, path, body, user);
    assert.ok(answer.status < 300, method + ' ' + path + ': ' + JSON.stringify(answer));
    return answer.body;
  }

  async create(type, attributes) {
    return (await this.ok('POST', type, this.resource(type, attributes))).data.id;
  }

  rows(table, where = 'true') {
    return this.target.sql(`SELECT * FROM ${table} WHERE tenant_id = '${this.id}' AND ${where}`);
  }

  async count(table, where) { return (await this.rows(table, where)).length; }

  status(to) { return this.target.send({ op: 'status', slug: this.slug, to }); }

  // The tables that still hold work, as the converter's own quiet check reads them.
  async busy() {
    const found = {};
    for (const [table, where] of [['outbox', 'true'], ['job_queue', "kind <> 'core.flow-step'"], ['search_reindex', "state <> 'DONE'"]]) {
      const rows = await this.rows(table, where);
      if (rows.length) found[table] = rows.map((row) => row.kind ?? row.subject ?? row.state);
    }
    return found;
  }

  async suspend() {
    // An operator suspends a tenant that has gone quiet. A reindex job whose batch was cut off
    // keeps its lease (`search.reindex.lease-seconds`, 120), so the wait is longer than that.
    let busy;
    await eventually(() => 'the tenant is quiet: ' + JSON.stringify(busy), async () => {
      busy = await this.busy();
      return !Object.keys(busy).length;
    }, 180);
    assert.equal((await this.status('SUSPENDED')).status, 200);
    await eventually('the status is published', async () => !(await this.count('outbox')));
  }
}
