/** P10.17 extraction and grants through the streaming standby as a restricted login. */
import { execFile } from 'node:child_process';
import { promisify } from 'node:util';
import { expect, test } from '@playwright/test';
import { admin, call, create, dropScratch, need, platformAdmin, resourceOf, resourcesOf, scratchCollection, show, uniqueName } from '../support/api';
import { forSlice } from '../support/slices';
import { setPlatformSetting } from '../support/platform-settings';
import { finishedJobRun, runNow } from '../support/flows';

const exec = promisify(execFile);
const project = process.env.ANALYTICS_REPLICA_COMPOSE_PROJECT;
const grants = '/api/admin/analytics-grants';

async function sql(replica: boolean, query: string, role?: string): Promise<string> {
  const container = `${project}-${replica ? 'postgres-analytics-replica' : 'postgres'}-1`;
  const { stdout } = await exec('docker', ['exec', ...(role ? ['-e', 'PGPASSWORD=analytics-acceptance-reader'] : []), container,
    'psql', '-X', ...(role ? ['-h', '127.0.0.1'] : []), '-U', role ?? 'postgres', '-d', 'kelta_next', '-v', 'ON_ERROR_STOP=1', '-Atqc', query]);
  return stdout.trim();
}

test.describe('P10.17 analytics extraction', forSlice('p10/17'), () => {
  test('R13 R16 R23 R24 R30 R31 R39 a restricted reader extracts changes and tombstones from the standby until its grant is revoked', async ({ request }) => {
    test.skip(!project, 'needs the analytics streaming replica overlay');
    expect(project).toMatch(/^[a-z0-9][a-z0-9_-]*$/);
    test.setTimeout(120_000);
    const operator = need(platformAdmin, 'needs an authenticated platform admin session');
    const restore = await setPlatformSetting(request, operator, 'analytics.enabled', true);
    const restoreDeprecation = await setPlatformSetting(request, operator, 'analytics.deprecation.min-days', 1);
    const role = uniqueName('extract').replace(/[^a-z0-9_]/g, '').slice(0, 40);
    const name = uniqueName('extract').replace(/[^a-z0-9]/g, '').slice(0, 32);
    const scratch = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }], undefined, uniqueName('an').replace(/_/g, '-'));
    let id: string | undefined;
    let grantId: string | undefined;
    try {
      await sql(false, `CREATE ROLE ${role} LOGIN PASSWORD 'analytics-acceptance-reader'; GRANT kn_analytics_reader TO ${role}; ALTER ROLE ${role} SET default_transaction_read_only = on`);
      const tenant = await sql(false, `SELECT id FROM tenant WHERE slug = 'dev'`);
      expect(tenant).toMatch(/^[0-9a-f-]{36}$/);
      const declaration = await create(request, admin, '/api/analytics-schemas', 'analytics-schemas', {
        name, displayName: name, version: 1, policy: {}, views: [{ name: 'rows', collection: scratch.name, description: 'Extraction rows', columns: [{ field: 'title', description: 'Title' }], changeTracking: true }],
      });
      expect(declaration.status, show(declaration)).toBe(201);
      id = resourceOf(declaration).id;
      const schema = await sql(false, `SELECT nspname FROM pg_namespace WHERE nspname LIKE 'an_%__${name}_v1'`);
      expect(schema).toMatch(/^an_[a-z0-9_]+$/);
      const granted = await create(request, operator, grants, 'analytics-grants', { role, tenant, declarations: [name] });
      expect(granted.status, show(granted)).toBe(201);
      grantId = resourceOf(granted).id;
      const record = await create(request, admin, `/api/${scratch.name}`, scratch.name, { title: 'before' });
      expect(record.status, show(record)).toBe(201);
      const recordId = resourceOf(record).id;
      await expect.poll(() => sql(true, `SELECT title || '|' || _change_kind FROM ${schema}.rows`, role).catch(() => ''), { timeout: 20_000 }).toBe('before|C');
      const updated = await call(request, admin, 'PATCH', `/api/${scratch.name}/${recordId}`, { data: { type: scratch.name, id: recordId, attributes: { title: 'after' } } });
      expect(updated.status, show(updated)).toBe(200);
      await expect.poll(() => sql(true, `SELECT title || '|' || _change_kind FROM ${schema}.rows`, role), { timeout: 20_000 }).toBe('after|U');
      expect(await sql(true, `SELECT count(*) FROM ${schema}._columns WHERE column_name = 'title'`, role)).toBe('1');
      const fields = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${scratch.id}&filter[name][eq]=title`);
      expect(fields.status, show(fields)).toBe(200);
      const field = resourcesOf(fields)[0];
      expect(field).toBeDefined();
      const classified = await call(request, admin, 'PATCH', `/api/fields/${field.id}`, { data: { type: 'fields', id: field.id, attributes: { classification: 'pii' } } });
      expect(classified.status, show(classified)).toBe(200);
      await expect.poll(() => sql(true, `SELECT (title IS NULL)::text FROM ${schema}.rows`, role), { timeout: 20_000 }).toBe('true');
      const blocked = await call(request, admin, 'GET', `/api/analytics-schemas/${id}`);
      expect(blocked.status, show(blocked)).toBe(200);
      expect(resourceOf(blocked).attributes.drift).toBe('BLOCKED_COLUMN');

      await expect(sql(true, 'SELECT id FROM public.tenant', role)).rejects.toThrow(/permission denied/);
      await expect(sql(true, `SELECT 1; SET ROLE kn_platform`, role)).rejects.toThrow(/permission denied/);
      expect(await sql(false, 'SHOW transaction_read_only', role)).toBe('on');
      expect(await sql(false, `SELECT has_table_privilege(current_user, '${schema}.rows', 'DELETE')`, role)).toBe('f');
      await expect(sql(false, `DELETE FROM ${schema}.rows`, role)).rejects.toThrow(/read-only|permission denied|cannot delete from view/);
      const deleted = await call(request, admin, 'DELETE', `/api/${scratch.name}/${recordId}`);
      expect(deleted.status, show(deleted)).toBe(204);
      await expect.poll(() => sql(true, `SELECT (title IS NULL)::text || '|' || _change_kind FROM ${schema}.rows WHERE _deleted`, role), { timeout: 20_000 }).toBe('true|D');
      const revoked = await call(request, operator, 'DELETE', `${grants}/${grantId}`);
      expect(revoked.status, show(revoked)).toBe(204);
      grantId = undefined;
      await expect.poll(() => sql(true, `SELECT has_schema_privilege(current_user, '${schema}', 'USAGE')`, role), { timeout: 20_000 }).toBe('f');
      await expect(sql(true, `SELECT * FROM ${schema}.rows`, role)).rejects.toThrow(/permission denied/);
      const sunset = new Date(Date.now() + 2 * 86_400_000).toISOString().slice(0, 10);
      const deprecated = await call(request, admin, 'PATCH', `/api/analytics-schemas/${id}`, { data: { type: 'analytics-schemas', id, attributes: { status: 'deprecated', sunsetAt: sunset } } });
      expect(deprecated.status, show(deprecated)).toBe(200);
      const retire = () => call(request, admin, 'PATCH', `/api/analytics-schemas/${id}`, { data: { type: 'analytics-schemas', id, attributes: { status: 'retired' } } });
      const early = await retire();
      expect(early.status, show(early)).toBe(409);
      // Advance the isolated declaration's stored sunset to exercise retirement without a multi-day wait.
      await sql(false, `UPDATE analytics_schema SET sunset_at = CURRENT_DATE - 1 WHERE tenant_id = '${tenant}' AND name = '${name}'`);
      const retired = await retire();
      expect(retired.status, show(retired)).toBe(200);
      id = undefined;
      await expect.poll(() => sql(true, `SELECT count(*) FROM pg_namespace WHERE nspname = '${schema}'`), { timeout: 20_000 }).toBe('0');

    } finally {
      if (grantId) await call(request, operator, 'DELETE', `${grants}/${grantId}`);
      if (id) await call(request, admin, 'PATCH', `/api/analytics-schemas/${id}`, { data: { type: 'analytics-schemas', id, attributes: { status: 'deprecated', sunsetAt: new Date(Date.now() + 90 * 86_400_000).toISOString().slice(0, 10) } } });
      await sql(false, `DROP ROLE IF EXISTS ${role}`);
      await dropScratch(request, admin, scratch);
      await restoreDeprecation();
      await restore();
    }
  });

  test('R14 R24 R25 a node grant exposes only its subtree and expires on the standby', async ({ request }) => {
    test.skip(!project, 'needs the analytics streaming replica overlay');
    expect(project).toMatch(/^[a-z0-9][a-z0-9_-]*$/);
    test.setTimeout(120_000);
    const operator = need(platformAdmin, 'needs an authenticated platform admin session');
    const restore = await setPlatformSetting(request, operator, 'analytics.enabled', true);
    const role = uniqueName('node_reader').replace(/[^a-z0-9_]/g, '').slice(0, 40);
    const name = uniqueName('extractnode').replace(/[^a-z0-9]/g, '').slice(0, 32);
    const nodeType = uniqueName('extract-node').replace(/_/g, '-');
    const scratch = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }], undefined, uniqueName('an').replace(/_/g, '-'));
    const nodes: string[] = [];
    const records: string[] = [];
    let typeId: string | undefined;
    let declarationId: string | undefined;
    let grantId: string | undefined;
    try {
      await sql(false, `CREATE ROLE ${role} LOGIN PASSWORD 'analytics-acceptance-reader'; GRANT kn_analytics_reader TO ${role}; ALTER ROLE ${role} SET default_transaction_read_only = on`);
      const tenant = await sql(false, `SELECT id FROM tenant WHERE slug = 'dev'`);
      expect(tenant).toMatch(/^[0-9a-f-]{36}$/);
      const roots = await call(request, admin, 'GET', '/api/org-nodes?filter[nodeType][eq]=root');
      expect(roots.status, show(roots)).toBe(200);
      const root = resourcesOf(roots)[0].id;
      const type = await create(request, admin, '/api/org-node-types', 'org-node-types', { name: nodeType, displayName: 'Extraction node', allowedParents: ['root'] });
      expect(type.status, show(type)).toBe(201);
      typeId = resourceOf(type).id;
      for (const label of ['owned', 'sibling']) {
        const node = await create(request, admin, '/api/org-nodes', 'org-nodes', { name: `${name}-${label}`, nodeType }, { parent: { data: { type: 'org-nodes', id: root } } });
        expect(node.status, show(node)).toBe(201);
        const nodeId = resourceOf(node).id;
        nodes.push(nodeId);
        const record = await create(request, admin, `/api/${scratch.name}`, scratch.name, { title: label }, { orgNode: { data: { type: 'org-nodes', id: nodeId } } });
        expect(record.status, show(record)).toBe(201);
        records.push(resourceOf(record).id);
      }
      const ownNode = await sql(false, `SELECT id FROM org_node WHERE tenant_id = '${tenant}' AND name = '${name}-owned'`);
      expect(ownNode).toMatch(/^[0-9a-f-]{36}$/);
      const declaration = await create(request, admin, '/api/analytics-schemas', 'analytics-schemas', { name, displayName: name, version: 1, policy: {}, views: [{ name: 'rows', collection: scratch.name, description: 'Node scoped extraction', columns: [{ field: 'title', description: 'Title' }] }] });
      expect(declaration.status, show(declaration)).toBe(201);
      declarationId = resourceOf(declaration).id;
      const schema = await sql(false, `SELECT nspname FROM pg_namespace WHERE nspname LIKE 'an_%__${name}_v1'`);
      expect(schema).toMatch(/^an_[a-z0-9_]+$/);
      const granted = await create(request, operator, grants, 'analytics-grants', { role, tenant, declarations: [name], orgNode: ownNode });
      expect(granted.status, show(granted)).toBe(201);
      grantId = resourceOf(granted).id;
      const scoped = await sql(false, `SELECT nspname FROM pg_namespace WHERE nspname LIKE '${schema}__n%'`);
      expect(scoped).toMatch(/^an_[a-z0-9_]+$/);
      await expect.poll(() => sql(true, `SELECT title FROM ${scoped}.rows ORDER BY title`, role).catch(() => ''), { timeout: 20_000 }).toBe('owned');
      expect(await sql(true, `SELECT has_schema_privilege(current_user, '${schema}', 'USAGE')`, role)).toBe('f');
      await expect(sql(true, `SELECT * FROM ${schema}.rows`, role)).rejects.toThrow(/permission denied/);
      // Move the expiry clock past this grant in the isolated database so the scheduled job,
      // rather than the PATCH or DELETE route, must remove its managed privileges.
      expect(grantId).toMatch(/^[0-9a-f-]{36}$/);
      await sql(false, `UPDATE analytics_grant SET expires_at = clock_timestamp() - interval '1 second' WHERE id = '${grantId}'`);
      expect(await sql(true, `SELECT has_schema_privilege(current_user, '${scoped}', 'USAGE')`, role)).toBe('t');
      const jobs = await call(request, admin, 'GET', '/api/scheduled-jobs?filter[jobType]=core.analytics.maintain');
      expect(jobs.status, show(jobs)).toBe(200);
      const queued = await runNow(request, admin, resourcesOf(jobs)[0].id);
      expect(queued.status, show(queued)).toBe(201);
      expect((await finishedJobRun(request, admin, resourceOf(queued).id)).attributes.status).toBe('SUCCEEDED');
      const expired = await call(request, operator, 'GET', `${grants}/${grantId}`);
      expect(expired.status, show(expired)).toBe(200);
      expect(resourceOf(expired).attributes.state).toBe('EXPIRED');
      await expect.poll(() => sql(true, `SELECT count(*) FROM pg_namespace WHERE nspname = '${scoped}'`), { timeout: 20_000 }).toBe('0');
      const removed = await call(request, operator, 'DELETE', `${grants}/${grantId}`);
      expect(removed.status, show(removed)).toBe(204);
      grantId = undefined;
    } finally {
      if (grantId) await call(request, operator, 'DELETE', `${grants}/${grantId}`);
      for (const record of records) await call(request, admin, 'DELETE', `/api/${scratch.name}/${record}`);
      if (declarationId) await call(request, admin, 'PATCH', `/api/analytics-schemas/${declarationId}`, { data: { type: 'analytics-schemas', id: declarationId, attributes: { status: 'deprecated', sunsetAt: new Date(Date.now() + 90 * 86_400_000).toISOString().slice(0, 10) } } });
      for (const node of nodes) await call(request, admin, 'DELETE', `/api/org-nodes/${node}`);
      if (typeId) await call(request, admin, 'DELETE', `/api/org-node-types/${typeId}`);
      await sql(false, `DROP ROLE IF EXISTS ${role}`);
      await dropScratch(request, admin, scratch);
      await restore();
    }
  });

  test('R39 an unmanaged grant remains a record without issuing platform role DDL', async ({ request }) => {
    test.skip(!project, 'needs an isolated analytics stack to seed the external placement grant intent');
    expect(project).toMatch(/^[a-z0-9][a-z0-9_-]*$/);
    test.setTimeout(90_000);
    const operator = need(platformAdmin, 'needs an authenticated platform admin session');
    const restore = await setPlatformSetting(request, operator, 'analytics.enabled', true);
    const role = uniqueName('customer_reader').replace(/[^a-z0-9_]/g, '').slice(0, 40);
    const name = uniqueName('externalgrant').replace(/[^a-z0-9]/g, '').slice(0, 32);
    const scratch = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }], undefined, uniqueName('an').replace(/_/g, '-'));
    let declarationId: string | undefined;
    let grantId: string | undefined;
    try {
      const tenant = await sql(false, `SELECT id FROM tenant WHERE slug = 'dev'`);
      expect(tenant).toMatch(/^[0-9a-f-]{36}$/);
      // p8/01 placement is not implemented yet. Seed the state that external provisioning will
      // produce; test the existing live grant lifecycle without pretending the tenant is external.
      grantId = await sql(false, `INSERT INTO analytics_grant (id, tenant, role, declarations, state) VALUES (gen_random_uuid(), '${tenant}', '${role}', ARRAY['${name}'], 'UNMANAGED') RETURNING id`);
      expect(grantId).toMatch(/^[0-9a-f-]{36}$/);
      const grant = await call(request, operator, 'GET', `${grants}/${grantId}`);
      expect(grant.status, show(grant)).toBe(200);
      expect(resourceOf(grant).attributes).toMatchObject({ role, state: 'UNMANAGED' });
      // There is deliberately no local login with this customer role name. Applying a declaration
      // would fail if it attempted a GRANT against the local cluster.
      const declaration = await create(request, admin, '/api/analytics-schemas', 'analytics-schemas', { name, displayName: name, version: 1, policy: {}, views: [{ name: 'rows', collection: scratch.name, description: 'Customer-owned extraction grant', columns: [{ field: 'title', description: 'Title' }] }] });
      expect(declaration.status, show(declaration)).toBe(201);
      declarationId = resourceOf(declaration).id;
      const schema = await sql(false, `SELECT nspname FROM pg_namespace WHERE nspname LIKE 'an_%__${name}_v1'`);
      expect(schema).toMatch(/^an_[a-z0-9_]+$/);
      // A same-name, unrelated local login must keep its preexisting privileges when a customer
      // grant changes or lapses.
      await sql(false, `CREATE ROLE ${role} LOGIN; GRANT USAGE ON SCHEMA ${schema} TO ${role}`);
      const update = await call(request, operator, 'PATCH', `${grants}/${grantId}`, { data: { type: 'analytics-grants', id: grantId, attributes: { declarations: [], expiresAt: new Date(Date.now() - 60000).toISOString() } } });
      expect(update.status, show(update)).toBe(200);
      expect(resourceOf(update).attributes.state).toBe('UNMANAGED');
      const listed = await call(request, admin, 'GET', '/api/scheduled-jobs?filter[jobType]=core.analytics.maintain');
      expect(listed.status, show(listed)).toBe(200);
      const job = resourcesOf(listed)[0];
      expect(job).toBeDefined();
      const queued = await runNow(request, admin, job.id);
      expect(queued.status, show(queued)).toBe(201);
      const finished = await finishedJobRun(request, admin, resourceOf(queued).id);
      expect(finished.attributes.status).toBe('SUCCEEDED');
      const expired = await call(request, operator, 'GET', `${grants}/${grantId}`);
      expect(expired.status, show(expired)).toBe(200);
      expect(resourceOf(expired).attributes.state).toBe('EXPIRED');
      expect(await sql(false, `SELECT has_schema_privilege('${role}', '${schema}', 'USAGE')`)).toBe('t');
      const removed = await call(request, operator, 'DELETE', `${grants}/${grantId}`);
      expect(removed.status, show(removed)).toBe(204);
      grantId = undefined;
      expect(await sql(false, `SELECT has_schema_privilege('${role}', '${schema}', 'USAGE')`)).toBe('t');
      await sql(false, `REVOKE USAGE ON SCHEMA ${schema} FROM ${role}`);
    } finally {
      if (grantId) await call(request, operator, 'DELETE', `${grants}/${grantId}`);
      if (declarationId) await call(request, admin, 'PATCH', `/api/analytics-schemas/${declarationId}`, { data: { type: 'analytics-schemas', id: declarationId, attributes: { status: 'deprecated', sunsetAt: new Date(Date.now() + 90 * 86_400_000).toISOString().slice(0, 10) } } });
      await sql(false, `DROP OWNED BY ${role}`).catch(() => '');
      await sql(false, `DROP ROLE IF EXISTS ${role}`);
      await dropScratch(request, admin, scratch);
      await restore();
    }
  });
});
