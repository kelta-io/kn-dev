/** P2/20 API contracts over real Next HTTP, not an export mock.
 * Concurrent PostgreSQL proofs are kn-core's (`authz_it::config_export`).
 */
import { createHash } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';
import { call, isRecord, member, uniqueName, type Client } from '../support/api';
import { configTypes, items } from '../support/config';
import { createCollection, createField, dropCollection } from '../support/builders';
import { forSlice } from '../support/slices';

interface ExportFile { path: string; content: string; bytes: number; sha256: string }
interface ManifestItem { type: string; key: string; file: string }
interface Exported { digest: string; files: ExportFile[]; manifest: Record<string, unknown>; entries: ManifestItem[] }
const path = '/api/admin/config/exports';
const sha = (content: string) => createHash('sha256').update(content, 'utf8').digest('hex');

/** Independent byte-framing check of the real server's file-set digest; not an exporter. */
function fileSetDigest(files: readonly ExportFile[]): string {
  const hash = createHash('sha256').update(Buffer.from('kn-config-tree\0v1\0', 'ascii'));
  const length = (n: number) => {
    if (!Number.isSafeInteger(n) || n < 0) throw new Error('invalid digest frame length');
    const bytes = Buffer.alloc(8);
    bytes.writeBigUInt64BE(BigInt(n));
    hash.update(bytes);
  };
  length(files.length);
  // The real response's canonical byte ordering and path uniqueness are checked below.
  for (const file of files) {
    const path = Buffer.from(file.path, 'utf8');
    const content = Buffer.from(file.content, 'utf8');
    length(path.length); hash.update(path);
    length(content.length); hash.update(content);
  }
  return hash.digest('hex');
}

async function exportConfig(request: APIRequestContext, attrs: Record<string, unknown> = {}, client?: Client): Promise<Exported> {
  const result = await call(request, 'POST', path, { data: { type: 'config-exports', attributes: attrs } }, client);
  expect(result.status, 'complete current-authority export must succeed; do not print config contents').toBe(200);
  expect(result.headers['content-type']?.startsWith('application/vnd.api+json')).toBe(true);
  expect(result.headers['cache-control']?.includes('no-store')).toBe(true);
  const data = isRecord(result.body.data) ? result.body.data : {};
  expect(data.type).toBe('config-exports');
  const attributes = isRecord(data.attributes) ? data.attributes : {};
  expect(attributes.formatVersion).toBe(1);
  expect(typeof attributes.digest === 'string' && /^[0-9a-f]{64}$/.test(attributes.digest)).toBe(true);
  expect(data.id === attributes.digest).toBe(true);
  expect(Array.isArray(attributes.files)).toBe(true);
  const files: ExportFile[] = [];
  for (const raw of Array.isArray(attributes.files) ? attributes.files : []) {
    expect(isRecord(raw), 'file entry shape').toBe(true);
    if (!isRecord(raw)) throw new Error('file entry shape');
    expect(Object.keys(raw).sort()).toEqual(['bytes', 'content', 'path', 'sha256']);
    expect(typeof raw.path === 'string' && typeof raw.content === 'string' && typeof raw.sha256 === 'string' && typeof raw.bytes === 'number').toBe(true);
    const file = raw as unknown as ExportFile;
    expect(file.path.startsWith('/') || file.path.includes('\\') || file.path.split('/').some(p => p === '' || p === '.' || p === '..'), 'only safe relative canonical paths').toBe(false);
    expect(Buffer.byteLength(file.content, 'utf8') === file.bytes, 'UTF8 byte count').toBe(true);
    expect(sha(file.content) === file.sha256, 'actual content matches file digest').toBe(true);
    if (file.path === 'config-tree.json' || file.path.startsWith('environments/')) {
      expect(file.content.endsWith('\n') && !file.content.endsWith('\n\n') && !file.content.includes('\r'), 'canonical JSON newline layout').toBe(true);
      try { JSON.parse(file.content); } catch { throw new Error('export file contains invalid JSON'); }
    }
    files.push(file);
  }
  const paths = files.map(f => f.path);
  expect(new Set(paths).size === paths.length, 'manifest file paths are unique').toBe(true);
  expect(new Set(paths.map(p => p.toLowerCase())).size === paths.length, 'case-folded paths are unique').toBe(true);
  expect(paths.every((p, i) => i === 0 || Buffer.compare(Buffer.from(paths[i-1] as string, 'utf8'), Buffer.from(p, 'utf8')) < 0), 'paths are sorted').toBe(true);
  expect(fileSetDigest(files) === attributes.digest, 'file-set digest binds every exact path and byte, including the manifest').toBe(true);
  const manifestFile = files.find(f => f.path === 'config-tree.json');
  if (!manifestFile) throw new Error('canonical manifest missing');
  let manifest: unknown;
  try { manifest = JSON.parse(manifestFile.content); } catch { throw new Error('invalid manifest JSON'); }
  expect(isRecord(manifest)).toBe(true);
  if (!isRecord(manifest)) throw new Error('manifest must be object');
  expect(manifest.formatVersion).toBe(1);
  expect(Array.isArray(manifest.items)).toBe(true);
  const entries: ManifestItem[] = [];
  for (const entry of Array.isArray(manifest.items) ? manifest.items : []) {
    expect(isRecord(entry) && typeof entry.type === 'string' && typeof entry.key === 'string' && typeof entry.file === 'string').toBe(true);
    entries.push(entry as ManifestItem);
  }
  expect(entries.every(e => paths.includes(e.file)), 'every item points to an emitted file').toBe(true);
  expect(paths.every(p => !paths.some(other => other !== p && other.startsWith(p + '/'))), 'no file/directory prefix collision').toBe(true);
  expect(Array.isArray(manifest.files), 'closed manifest inventories all data files').toBe(true);
  const inventory = Array.isArray(manifest.files) ? manifest.files : [];
  const dataFiles = files.filter(file => file.path !== 'config-tree.json');
  expect(inventory.length === dataFiles.length, 'exact inventory count').toBe(true);
  const listed = new Set<string>();
  for (const raw of inventory) {
    if (!isRecord(raw) || typeof raw.path !== 'string') throw new Error('manifest file record shape');
    expect(Object.keys(raw).sort()).toEqual(['bytes', 'path', 'sha256']);
    expect(listed.has(raw.path), 'no duplicate manifest record').toBe(false);
    listed.add(raw.path);
    const actual = dataFiles.find(file => file.path === raw.path);
    expect(Boolean(actual) && actual?.bytes === raw.bytes && actual?.sha256 === raw.sha256, 'manifest record matches exact emitted bytes/hash').toBe(true);
  }
  expect(dataFiles.every(file => listed.has(file.path)), 'no extra or missing data file').toBe(true);
  for (const entry of entries) {
    const file = files.find(f => f.path === entry.file);
    if (!file) throw new Error('item file missing');
    expect(file.content.endsWith('\n') && !file.content.endsWith('\n\n') && !file.content.includes('\r'), 'item JSON canonical newline layout').toBe(true);
    try { JSON.parse(file.content); } catch { throw new Error('invalid item JSON'); }
  }
  expect(Object.keys(manifest).some(k => ['exportedAt', 'tenantId', 'instanceId'].includes(k)), 'portable manifest has no volatile installation identity').toBe(false);
  return { digest: String(attributes.digest), files, manifest, entries };
}

test.describe('config tree export', forSlice('p2/20'), () => {
  test('whole export contains exactly every registered inTree item', async ({ request }) => {
    const name = uniqueName();
    const id = await createCollection(request, name);
    try {
      await createField(request, id, { name: 'title', fieldType: 'STRING' });
      const expected: string[] = [];
      for (const type of await configTypes(request)) {
        for (const item of await items(request, type.name)) if (item.inTree) expected.push(`${type.name}/${item.key}`);
      }
      const result = await exportConfig(request);
      const found = result.entries.map(e => `${e.type}/${e.key}`).sort();
      expect(found).toEqual(expected.sort());
      expect(result.entries.some(e => e.type === 'collections' && e.key === name)).toBe(true);
      expect(result.entries.some(e => ['users', 'record-versions', 'email-messages'].includes(e.type))).toBe(false);
    } finally { await dropCollection(request, id); }
  });

  test('maximum Unicode profile key remains reversible without truncation or key hashing', async ({ request }) => {
    // Core's maxLength counts UTF-16 units: 127 astral characters and one more make its 255.
    const name = `${'😀'.repeat(127)}x`;
    const created = await call(request, 'POST', '/api/profiles', { data: { type: 'profiles', attributes: { name } } });
    expect(created.status, 'actual maximum legal Unicode key fixture').toBe(201);
    const id = isRecord(created.body.data) ? String(created.body.data.id) : '';
    try {
      const result = await exportConfig(request, { roots: [{ type: 'profiles', key: name }] });
      const entry = result.entries.find(item => item.type === 'profiles' && item.key === name);
      if (!entry) throw new Error('maximum key item missing');
      expect(Buffer.byteLength(entry.file, 'utf8') > 1500 && Buffer.byteLength(entry.file, 'utf8') <= 8192, 'full reversible path, not a hash or truncated key').toBe(true);
      const chunks = entry.file.split('/').slice(1, -1);
      expect(chunks.length > 1 && chunks.every(chunk => chunk.startsWith('k~') && chunk.length <= 182)).toBe(true);
      const encoded = chunks.map(chunk => chunk.slice(2)).join('');
      expect(decodeURIComponent(encoded) === name, 'decode once restores complete key').toBe(true);
      const file = result.files.find(file => file.path === entry.file);
      if (!file) throw new Error('maximum key file missing');
      const item: unknown = JSON.parse(file.content);
      expect(isRecord(item) && item.name === name).toBe(true);
    } finally { expect((await call(request, 'DELETE', `/api/profiles/${id}`)).status).toBe(204); }
  });

  test('repeat exports have byte-identical paths contents and digest', async ({ request }) => {
    const one = await exportConfig(request);
    const two = await exportConfig(request);
    expect(one.digest === two.digest, 'stable complete export digest').toBe(true);
    expect(one.files.length === two.files.length).toBe(true);
    expect(one.files.every((file, index) => file.path === two.files[index]?.path && file.content === two.files[index]?.content), 'exact bytes without logging their contents').toBe(true);
  });

  test('explicit empty roots stays empty rather than widening to tenant', async ({ request }) => {
    const result = await exportConfig(request, { roots: [] });
    expect(result.entries.length).toBe(0);
    expect(result.files.some(f => f.path === 'config-tree.json')).toBe(true);
  });

  test('collection selection follows directed closure without shared-dependency fanout', async ({ request }) => {
    const name = uniqueName();
    const id = await createCollection(request, name);
    const unrelatedName = uniqueName();
    const unrelated = await createCollection(request, unrelatedName);
    const sharedName = uniqueName();
    const shared = await call(request, 'POST', '/api/global-picklists', { data: {
      type: 'global-picklists', attributes: { name: sharedName, displayName: 'Shared export fixture', values: [{ value: 'open', label: 'Open' }], restricted: true },
    } });
    expect(shared.status, 'real shared tenant dependency').toBe(201);
    const sharedId = isRecord(shared.body.data) ? String(shared.body.data.id) : '';
    try {
      await createField(request, id, { name: 'title', fieldType: 'STRING' });
      await createField(request, unrelated, { name: 'title', fieldType: 'STRING' });
      for (const owner of [id, unrelated]) {
        await createField(request, owner, { name: 'state', fieldType: 'PICKLIST', picklist: { global: sharedName } });
      }
      const result = await exportConfig(request, { roots: [{ type: 'collections', key: name }], closure: 'dependants-with-dependencies' });
      expect(result.entries.some(e => e.type === 'collections' && e.key === unrelatedName), 'shared catalog dependency must not fan out to unrelated collection').toBe(false);
      expect(result.entries.some(e => e.type === 'fields' && e.key.startsWith(`${unrelatedName}.`))).toBe(false);
      expect(result.entries.some(e => e.type === 'global-picklists' && e.key === sharedName), 'include shared inTree dependency without unrelated reverse consumers').toBe(true);
      const field = result.entries.find(e => e.type === 'fields' && e.key === `${name}.title`);
      expect(Boolean(field)).toBe(true);
      const file = result.files.find(f => f.path === field?.file);
      if (!file) throw new Error('selected field file missing');
      const content: unknown = JSON.parse(file.content);
      expect(isRecord(content) && content.collectionId === name, 'physical reference exported by declared natural key').toBe(true);
      expect(isRecord(content) && Object.hasOwn(content, 'id')).toBe(false);
    } finally {
      await dropCollection(request, unrelated);
      await dropCollection(request, id);
      expect((await call(request, 'DELETE', `/api/global-picklists/${sharedId}`)).status).toBe(204);
    }
  });

  test('excluded types remain excluded from collection closure', async ({ request }) => {
    const result = await exportConfig(request, { excludeTypes: ['fields'] });
    expect(result.entries.some(e => e.type === 'fields')).toBe(false);
  });

  test('anonymous export is denied before configuration disclosure', async ({ request }) => {
    const denied = await call(request, 'POST', path, { data: { type: 'config-exports', attributes: {} } }, { label: 'anonymous', token: null });
    expect(denied.status).toBe(401);
    expect(Object.hasOwn(denied.body, 'data')).toBe(false);
  });

  test('ordinary member cannot export the tenant configuration', async ({ request }) => {
    if (!member) throw new Error('selected P2/20 gate requires MEMBER_TOKEN');
    const denied = await call(request, 'POST', path, { data: { type: 'config-exports', attributes: {} } }, member);
    expect(denied.status).toBe(403);
    expect(Object.hasOwn(denied.body, 'data')).toBe(false);
  });

  test('unknown types are an error rather than an empty successful export', async ({ request }) => {
    const refused = await call(request, 'POST', path, { data: { type: 'config-exports', attributes: { roots: [{ type: 'not-a-registered-config-type', key: 'absent' }] } } });
    expect(refused.status).toBe(400);
    expect(Object.hasOwn(refused.body, 'data')).toBe(false);
  });

  test('an authorized unknown natural key is not found', async ({ request }) => {
    const refused = await call(request, 'POST', path, { data: { type: 'config-exports', attributes: { roots: [{ type: 'collections', key: uniqueName() }] } } });
    expect(refused.status).toBe(404);
  });

  test('unknown options and path-like environment labels are refused', async ({ request }) => {
    for (const attributes of [{ surprise: true }, { environment: '../escape' }, { environment: 'A' }, { environment: 'a'.repeat(64) }, { environment: 'a\n' }]) {
      const refused = await call(request, 'POST', path, { data: { type: 'config-exports', attributes } });
      expect(refused.status).toBe(400);
      expect(Object.hasOwn(refused.body, 'data')).toBe(false);
    }
  });
  test('template sidecar preserves authored CRLF and exact long text bytes', async ({ request }) => {
    const key = uniqueName();
    const html = '<p>Acceptance</p>\r\n' + 'long authored text '.repeat(100);
    const created = await call(request, 'POST', '/api/message-templates', { data: {
      type: 'message-templates', attributes: { key, locale: 'en', name: 'Export acceptance', subject: 'Acceptance', html,
        variables: { type: 'object', properties: {}, additionalProperties: false } },
    } });
    expect(created.status, 'create real template, not a test-only type').toBe(201);
    const id = isRecord(created.body.data) ? String(created.body.data.id) : '';
    try {
      const result = await exportConfig(request, { roots: [{ type: 'message-templates', key: `${key}:en` }] });
      const entry = result.entries.find(e => e.type === 'message-templates' && e.key === `${key}:en`);
      const item = result.files.find(f => f.path === entry?.file);
      if (!item) throw new Error('template item file missing');
      const content: unknown = JSON.parse(item.content);
      const ref = isRecord(content) && isRecord(content.html) ? content.html.$knFile : undefined;
      expect(typeof ref, 'owning type publishes declarative sidecar metadata').toBe('string');
      const sidecar = result.files.find(f => f.path === ref);
      expect(Boolean(sidecar), 'declared sidecar is in the bounded file set').toBe(true);
      expect(sidecar?.content === html, 'sidecar preserves all exact authored bytes').toBe(true);
    } finally {
      expect((await call(request, 'DELETE', `/api/message-templates/${id}`)).status).toBe(204);
    }
  });

  test('schema-from environment value appears only in the selected overlay', async ({ request }) => {
    const key = 'edge.cors.allowed-origin-patterns';
    const listed = await call(request, 'GET', `/api/setting-values?filter[key][eq]=${encodeURIComponent(key)}`);
    expect(listed.status).toBe(200);
    const rows = Array.isArray(listed.body.data) ? listed.body.data.filter(isRecord) : [];
    const original = rows.find(row => isRecord(row.attributes) && row.attributes.scope === 'tenant');
    const before = original && isRecord(original.attributes) ? original.attributes.value : undefined;
    let id = original ? String(original.id) : '';
    const value = ['https://config-export.example.com'];
    const set = await call(request, id ? 'PATCH' : 'POST', id ? `/api/setting-values/${id}` : '/api/setting-values', { data: {
      type: 'setting-values', ...(id ? { id } : {}), attributes: id ? { value } : { scope: 'tenant', key, value },
    } });
    expect([200, 201]).toContain(set.status);
    if (!id && isRecord(set.body.data)) id = String(set.body.data.id);
    try {
      const result = await exportConfig(request, { environment: 'acceptance', roots: [{ type: 'setting-values', key: `tenant:${key}` }] });
      const entry = result.entries.find(e => e.type === 'setting-values' && e.key === `tenant:${key}`);
      const file = result.files.find(f => f.path === entry?.file);
      if (!file) throw new Error('setting item file missing');
      const base: unknown = JSON.parse(file.content);
      expect(isRecord(base) ? base.value : null, 'original env array is replaced by exact position-preserving file marker').toEqual({ $knEnv: '/value' });
      const overlay = result.files.find(f => f.path === 'environments/e~acceptance.json');
      if (!overlay) throw new Error('selected environment overlay missing');
      const document: unknown = JSON.parse(overlay.content);
      const entries = isRecord(document) && Array.isArray(document.entries) ? document.entries.filter(isRecord) : [];
      const setting = entries.find(e => e.type === 'setting-values' && e.key === `tenant:${key}` && e.pointer === '/value');
      expect(Boolean(setting), 'schema-from x-kn-env pointer is present').toBe(true);
      expect(JSON.stringify(setting?.value) === JSON.stringify(value), 'overlay retains complete array value').toBe(true);
    } finally {
      const restored = original
        ? await call(request, 'PATCH', `/api/setting-values/${id}`, { data: { type: 'setting-values', id, attributes: { value: before } } })
        : await call(request, 'DELETE', `/api/setting-values/${id}`);
      expect(restored.status).toBe(original ? 200 : 204);
    }
  });

});
