// Copied into a clean consumer only after the host verifies the exact SDK artifact.
import assert from 'node:assert/strict';
import { writeFile, readFile } from 'node:fs/promises';
import { execFileSync } from 'node:child_process';
import { randomUUID } from 'node:crypto';
import { registerHooks } from 'node:module';
import { beginRunSecretCapture, markRunSecretCaptureIncomplete, registerRunSecret } from './run-secrets.ts';

let stage = 'import';
const pass = 'PASS installed Node SDK real metadata and typed CRUD/query/compound documents\n';
const fail = () => { throw new Error('installed Node probe failed'); };
async function exercise() {
  if (Number(process.versions.node.split('.')[0]) < 24 || !process.env.KN_GATE_SECRETS) fail();
  const { withCollectionPrefix } = await import('./wire.ts');
  const provenance = JSON.parse(await readFile('node_modules/@kn/sdk/PROVENANCE.json', 'utf8'));
  assert.equal(provenance.repository, 'kelta-io/kn-sdk-web');
  assert.equal(provenance.commit, process.env.KN_SDK_NODE_COMMIT);
  assert.match(provenance.commit, /^[0-9a-f]{40}$/);
  assert.equal(provenance.dirty, false);
  const guard = registerHooks({ resolve(specifier, context, next) {
    if (/^(?:react(?:\/|$)|@tanstack\/|node:)/.test(specifier)) fail();
    return next(specifier, context);
  } });
  let sdk;
  try { sdk = await import('@kn/sdk'); } finally { guard.deregister(); }
  registerRunSecret(process.env.API_TOKEN ?? '');
  const { generateTypes, schemasFromApi } = await import('@kn/sdk/codegen');
  stage = 'metadata';
  const base = sdk.parseBaseUrl(process.env.API_BASE_URL ?? '');
  // 30 s per call: a 5 s budget failed the CRUD stage's first write during a 7 s database stall
  // (gate 42976224571, split). Only an explicit fixture prefix collision retries a write.
  const timeoutMs = () => 30_000;
  const admin = sdk.createApiClient({ ...base, timeoutMs, session: sdk.tokenSession(process.env.API_TOKEN ?? '') });
  const me = (await admin.get('/api/me')).data.data;
  const profileId = me?.relationships?.profile?.data?.id;
  if (typeof profileId !== 'string') fail();
  const collections = [], grants = [];
  let patId, pat, failedStage, cleanupFailed = false;
  const suffix = randomUUID().replaceAll('-', '');
  const target = `acc_node_target_${suffix}`, subject = `acc_node_subject_${suffix}`;
  try {
    for (const [name, fields] of [[target, [{ name: 'name', type: 'STRING', required: true }]],
      [subject, [{ name: 'title', type: 'STRING', required: true }, { name: 'account', type: 'LOOKUP', reference: { collection: target }, required: true }]]]) {
      let requestedPrefix;
      const reply = await withCollectionPrefix(name, async (idPrefix) => {
        requestedPrefix = idPrefix;
        try {
          const response = await admin.post('/api/collection-definitions', { data: {
            type: 'collection-definitions', attributes: { name, idPrefix, displayName: 'Installed Node probe', fields: fields.map(field => ({ ...field, displayName: field.name })) },
          } });
          return { status: response.status, body: response.data };
        } catch (error) {
          // The SDK throws on non-2xx. Retry only the same precise prefix collision as the
          // acceptance helper; a name error, busy response or other failure must fail the probe.
          if (error instanceof sdk.ApiError && error.kind === 'http' && [400, 409].includes(error.status) &&
              error.errors.some(entry => ['unique', 'UNIQUE_VIOLATION'].includes(entry.code) && entry.source?.pointer === '/data/attributes/idPrefix')) {
            return { status: error.status, body: { errors: error.errors } };
          }
          throw error;
        }
      });
      assert.equal(reply.status, 201);
      const created = reply.body.data;
      const linkage = created?.relationships?.collection?.data;
      const id = linkage?.id;
      if (created?.id !== name || linkage?.type !== 'collections' || typeof id !== 'string' || !/^col_[0-9A-Za-z]{22}$/.test(id)) fail();
      const collection = reply.body.included?.find(row => row.type === 'collections' && row.id === id);
      if (collection?.attributes?.name !== name) fail();
      collections.push(id);
      assert.equal(collection.attributes.idPrefix, requestedPrefix);
      const grant = await sdk.records(admin, 'profile-object-permissions').create({
        attributes: { canRead: true, canCreate: true, canEdit: true, canDelete: true },
        relationships: { profileId: sdk.ref('profiles', profileId), collectionId: sdk.ref('collections', id) },
      });
      grants.push(grant.data.id);
    }
    // Metadata and grants propagate through the real registry before any data write.
    const deadline = Date.now() + 30_000;
    for (const name of [target, subject]) {
      for (;;) {
        try { await sdk.records(admin, name).list({ page: { size: 1 } }); break; }
        catch (error) {
          if (![403, 404, 503].includes(error?.status) || Date.now() >= deadline) fail();
          await new Promise(resolve => setTimeout(resolve, 100));
        }
      }
    }
    const completeCapture = beginRunSecretCapture();
    try {
      const minted = (await admin.post('/api/me/tokens', { data: { type: 'personal-access-tokens', attributes: {
        name: 'Installed Node SDK probe', expiresAt: new Date(Date.now() + 3_600_000).toISOString(),
      } } })).data.data;
      patId = minted?.id;
      pat = minted?.attributes?.token;
      if (typeof patId !== 'string' || typeof pat !== 'string' || !pat.startsWith('klt_')) fail();
      registerRunSecret(pat);
      completeCapture();
    } catch { markRunSecretCaptureIncomplete(); fail(); }
    const client = sdk.createApiClient({ ...base, timeoutMs, session: sdk.tokenSession(pat) });
    const schemas = await schemasFromApi(client);
    const selected = schemas.filter(schema => [target, subject].includes(schema.name));
    assert.equal(selected.length, 2);
    for (const schema of selected) {
      assert.match(schema.schemaHash, /^[0-9a-f]{64}$/);
      assert.equal(schema.schema['x-kn-type'], schema.name);
    }
    const schema = selected.find(schema => schema.name === subject).schema;
    assert.equal(schema.properties.account['x-kn-ref'].by, 'id');
    assert.equal(schema.properties.account['x-kn-ref'].type, target);
    stage = 'CLI';
    const cli = 'node_modules/@kn/sdk/dist/cli.js';
    const cliArgs = [cli, '--base-url', process.env.API_BASE_URL, '--out', 'live-types.ts'];
    const cliEnv = { PATH: process.env.PATH, HOME: process.env.HOME, KN_TOKEN: pat };
    execFileSync(process.execPath, cliArgs, { stdio: 'pipe', timeout: 45_000, env: cliEnv });
    execFileSync(process.execPath, [...cliArgs, '--check'], { stdio: 'pipe', timeout: 45_000, env: cliEnv });
    await writeFile('generated.ts', generateTypes(selected));
    await writeFile('typed-consumer.ts', typedConsumer(target, subject));
    // The compiler is the gate's locked tool, not an SDK source alias. Resolution of
    // @kn/sdk occurs solely through this consumer's own installed package.
    stage = 'compile';
    execFileSync(process.execPath, [process.argv[2], '--strict', '--skipLibCheck', 'false', '--module', 'NodeNext',
      '--moduleResolution', 'NodeNext', '--target', 'ES2023', '--lib', 'ES2023', '--types', 'node',
      '--typeRoots', process.argv[3], '--outDir', 'compiled', 'typed-consumer.ts', 'generated.ts'],
    { stdio: 'pipe', timeout: 30_000, env: { PATH: process.env.PATH, HOME: process.env.HOME } });
    const { checkRecords } = await import('./compiled/typed-consumer.js');
    stage = 'CRUD';
    await checkRecords(client);
  } catch (error) {
    failedStage = stage;
    throw error;
  } finally {
    stage = 'cleanup';
    // Always revoke the real PAT and remove only this probe's own grants/collections.
    if (patId) try { await admin.delete(`/api/me/tokens/${encodeURIComponent(patId)}`); } catch { cleanupFailed = true; }
    for (const id of grants.reverse()) try { await sdk.records(admin, 'profile-object-permissions').delete(id); } catch { cleanupFailed = true; }
    for (const id of collections.reverse()) try { await sdk.records(admin, 'collections').delete(id, { confirmDestructive: true }); } catch { cleanupFailed = true; }
    if (cleanupFailed) fail();
    if (failedStage) stage = failedStage;
  }
}
function typedConsumer(target, subject) {
  // Names are generated locally from UUID hex, never server-provided source fragments.
  if (![target, subject].every(value => /^[a-z][a-z0-9_]*$/.test(value))) fail();
  return `import assert from 'node:assert/strict';
import { records, related, includedIndex, ref, ApiError, type ApiClient } from '@kn/sdk';
import './generated.js';
export async function checkRecords(client: ApiClient): Promise<void> {
  const accounts = records(client, '${target}');
  const rows = records(client, '${subject}');
  if (false) {
    // @ts-expect-error The live generated collection must reject unknown write fields.
    await rows.create({ attributes: { inventedProperty: true } });
    // @ts-expect-error The live generated query must reject unknown sort fields.
    await rows.list({ sort: ['inventedProperty'] });
  }
  const account = await accounts.create({ attributes: { name: 'Account' } });
  const a = await rows.create({ attributes: { title: 'alpha' }, relationships: { account: ref('${target}', account.data.id) } });
  await rows.create({ attributes: { title: 'beta' }, relationships: { account: ref('${target}', account.data.id) } });
  const first = await rows.list({ filter: { title: { in: ['alpha', 'beta'] } }, sort: ['title', '-id'], page: { number: 1, size: 1 },
    fields: { '${subject}': ['title', 'account'], '${target}': ['name'] }, include: ['account'] });
  assert.equal(first.data.length, 1);
  const title: string = first.data[0]!.attributes.title;
  assert.equal(title, 'alpha');
  assert(first.document.links.next);
  const linked = related(first.document, first.data[0]!, 'account');
  assert(linked && !Array.isArray(linked));
  const linkedName: string = linked.attributes.name;
  assert.equal(linkedName, 'Account');
  assert(includedIndex(first.document).get('${target}')?.get(account.data.id));
  const pages = [];
  for await (const page of rows.pages({ sort: ['title'], page: { number: 1, size: 1 } })) pages.push(...page.data);
  assert.equal(pages.length, 2);
  const read = await rows.get(a.data.id, { include: ['account'] });
  assert.equal(typeof read.etag, 'string');
  const changed = await rows.update(a.data.id, { attributes: { title: 'updated' } }, { ifMatch: read.etag! });
  assert.equal(changed.data.attributes.title, 'updated');
  await assert.rejects(rows.update(a.data.id, { attributes: { title: 'stale' } }, { ifMatch: read.etag! }), error => error instanceof ApiError && error.status === 409 && error.code === 'STALE_WRITE');
  const latest = await rows.get(a.data.id);
  assert.equal(latest.data.attributes.title, 'updated');
  await rows.delete(a.data.id, { ifMatch: latest.etag! });
  await assert.rejects(rows.get(a.data.id), error => objectStatus(error) === 404);
}
function objectStatus(error: unknown): number | undefined {
  return typeof error === 'object' && error !== null && 'status' in error && typeof error.status === 'number' ? error.status : undefined;
}
`;
}
try { await exercise(); process.stdout.write(pass); }
catch { process.stderr.write('STAGE ' + stage + '\nFAIL installed Node SDK real Core probe (redacted)\n'); process.exitCode = 1; }
