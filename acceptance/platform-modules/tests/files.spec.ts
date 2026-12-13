/**
 * Draft P6/04 kn-files attachments (kn-dev specs/p6/04-files-attachments.md §6): create, upload
 * through a presigned link, complete, list, download and delete an attachment of a record; the
 * parent's read and edit access on every route; the tenant's size limit, type allow-list and byte
 * budget; and cleanup when the record or its collection goes. Real Next HTTP against a Phase 6
 * test stack whose store is MinIO (spec C17); the links go straight to the store.
 *
 * Every case makes its own collection and record and removes them. Platform settings a case
 * changes are restored after it. Links are bearer capabilities and are never printed.
 *
 * The file changes platform settings (the ceiling, the budget, link lifetimes): run it alone
 * (`--workers=1`, no other suite in parallel).
 *
 * The store is the Phase 6 test overlays' MinIO (compose/minio.yaml), set up by
 * acceptance/gate/fixtures.sh with KN_PHASE=6: the settings `files.store.*`, the platform credential
 * and tenant A's `kn-files-sweep` every minute. Run it with KN_PHASE=6 and KN_SLICES naming p6/04.
 *
 * Status (2026-11-20): written with the spec, revised after the reviewer bot (spec §9) and checked
 * against the slice's code (the ASCII `filename=` fallback drops characters, spec → Download; the
 * cleanup cases shorten the upload link's lifetime, spec → Lifecycle); typechecked, not yet run.
 */
import { randomUUID } from 'node:crypto';

import { expect, test } from '@playwright/test';

import {
  admin,
  anonymous,
  call,
  clearTenantValue,
  expectError,
  member,
  need,
  resourceOf,
  resourcesOf,
  setTenantValue,
  show,
  sleep,
  tenantB,
  until,
  writeTenantValue,
} from '../support/api';
import {
  ATTACHMENTS,
  EXE,
  HTML,
  PNG,
  complete,
  createAttachment,
  downloadLink,
  dropParent,
  expectNoStore,
  grant,
  linkOf,
  list,
  parentRecord,
  put,
  stored,
  uploadOf,
  type Parent,
} from '../support/files';
import { platformAdmin, removePlatformSetting, writePlatformSetting } from '../support/observability';
import { forSlice } from '../support/slices';

test.describe.configure({ mode: 'serial' });

/**
 * How long a case waits for the record-delete consumer or the sweep (spec C11, C12): three runs
 * of the test stack's one-minute sweep schedule (spec C17), plus the job's latency. An object goes
 * only once its upload link has expired (spec → Lifecycle), so the cleanup cases first shorten
 * `files.upload-url-ttl-seconds` to UPLOAD_TTL_SECONDS, its least value.
 */
const CLEANUP_WAIT_MS = 200_000;
const UPLOAD_TTL_SECONDS = 60;

test.describe('P6.04 kn-files attachments', forSlice('p6/04'), () => {
  const parents: Parent[] = [];
  const platformKeys: string[] = [];

  async function newParent(request: Parameters<typeof parentRecord>[0]): Promise<Parent> {
    const parent = await parentRecord(request);
    parents.push(parent);
    return parent;
  }

  async function platformSet(request: Parameters<typeof parentRecord>[0], key: string, value: unknown): Promise<void> {
    const operator = need(platformAdmin, 'needs PLATFORM_BASE_URL and PLATFORM_TOKEN');
    await writePlatformSetting(request, operator, key, value);
    platformKeys.push(key);
  }

  test.afterEach(async ({ request }) => {
    for (const parent of parents.splice(0)) await dropParent(request, parent);
    for (const key of platformKeys.splice(0)) {
      if (platformAdmin !== null) await removePlatformSetting(request, platformAdmin, key);
    }
  });

  test.describe('upload', () => {
    test('create, PUT and complete stores the file and lists it', async ({ request }) => {
      const parent = await newParent(request);
      const created = await createAttachment(request, admin, parent, PNG, { name: 'Zoë’s photo.png' });
      expect(created.status, show(created)).toBe(201);
      expectNoStore(created);
      const pending = resourceOf(created);
      expect(pending.type).toBe('attachments');
      expect(pending.attributes.status).toBe('PENDING');
      expect(pending.attributes.contentType).toBeNull();
      expect(pending.attributes).not.toHaveProperty('storageKey');
      const upload = uploadOf(created);
      expect(upload.method).toBe('PUT');
      expect(Object.keys(upload.headers).map((h) => h.toLowerCase()).sort()).toEqual(
        ['content-length', 'content-type', 'if-none-match', 'x-amz-checksum-sha256'],
      );
      expect(await put(request, upload, PNG)).toBe(200);
      const done = await complete(request, admin, pending.id);
      expect(done.status, show(done)).toBe(200);
      expectNoStore(done);
      expect(resourceOf(done).attributes).toMatchObject({ status: 'STORED', contentType: 'image/png', size: PNG.length, name: 'Zoë’s photo.png' });
      const listed = await list(request, admin, parent);
      expect(listed.status, show(listed)).toBe(200);
      expectNoStore(listed);
      expect(resourcesOf(listed).map((row) => row.id)).toEqual([pending.id]);
    });

    test('the link refuses bytes of another size or digest', async ({ request }) => {
      const parent = await newParent(request);
      const created = await createAttachment(request, admin, parent, PNG);
      const upload = uploadOf(created);
      const other = Buffer.from(PNG);
      other[other.length - 1] ^= 0xff;
      expect(await put(request, upload, other)).toBeGreaterThanOrEqual(400);
      expect(await put(request, upload, Buffer.concat([PNG, Buffer.from('x')]), { 'Content-Length': String(PNG.length + 1) })).toBeGreaterThanOrEqual(400);
      expectError(await complete(request, admin, String(resourceOf(created).id)), 409, 'ATTACHMENT_NOT_UPLOADED');
    });

    test('the link cannot write the object twice', async ({ request }) => {
      const parent = await newParent(request);
      const created = await createAttachment(request, admin, parent, PNG);
      const upload = uploadOf(created);
      expect(await put(request, upload, PNG)).toBe(200);
      expect(await put(request, upload, PNG)).toBe(412);
    });

    test('completing before the bytes arrive is 409 ATTACHMENT_NOT_UPLOADED', async ({ request }) => {
      const parent = await newParent(request);
      const created = await createAttachment(request, admin, parent, PNG);
      const id = String(resourceOf(created).id);
      expectError(await complete(request, admin, id), 409, 'ATTACHMENT_NOT_UPLOADED');
      const read = await call(request, admin, 'GET', `${ATTACHMENTS}/${id}`);
      expect(read.status, show(read)).toBe(200);
      expectNoStore(read);
      expect(resourceOf(read).attributes.status).toBe('PENDING');
    });

    test('completing twice answers the same STORED attachment', async ({ request }) => {
      const parent = await newParent(request);
      const id = await stored(request, admin, parent);
      const again = await complete(request, admin, id);
      expect(again.status, show(again)).toBe(200);
      expect(resourceOf(again).attributes.status).toBe('STORED');
    });
  });

  test.describe('access', () => {
    test('a record the member cannot read is 404 for every route', async ({ request }) => {
      const reader = need(member, 'needs MEMBER_TOKEN');
      const parent = await newParent(request);
      const id = await stored(request, admin, parent);
      expectError(await list(request, reader, parent), 404, 'NOT_FOUND');
      expectError(await call(request, reader, 'GET', `${ATTACHMENTS}/${id}`), 404, 'NOT_FOUND');
      expectError(await downloadLink(request, reader, id), 404, 'NOT_FOUND');
      expectError(await complete(request, reader, id), 404, 'NOT_FOUND');
      expectError(await call(request, reader, 'DELETE', `${ATTACHMENTS}/${id}`), 404, 'NOT_FOUND');
      expectError(await createAttachment(request, reader, parent, PNG), 404, 'NOT_FOUND');
      expectError(await call(request, reader, 'GET', `${ATTACHMENTS}/${randomUUID()}`), 404, 'NOT_FOUND');
    });

    test('a readable record the member cannot edit is 403 for create and delete', async ({ request }) => {
      const reader = need(member, 'needs MEMBER_TOKEN');
      const parent = await newParent(request);
      await grant(request, parent, reader, { canRead: true });
      const id = await stored(request, admin, parent);
      expect((await list(request, reader, parent)).status).toBe(200);
      expect((await downloadLink(request, reader, id)).status).toBe(201);
      expectError(await createAttachment(request, reader, parent, PNG), 403, 'ATTACHMENT_PARENT_NOT_EDITABLE');
      expectError(await call(request, reader, 'DELETE', `${ATTACHMENTS}/${id}`), 403, 'ATTACHMENT_PARENT_NOT_EDITABLE');
    });

    test('an editor who did not upload may delete', async ({ request }) => {
      const editor = need(member, 'needs MEMBER_TOKEN');
      const parent = await newParent(request);
      await grant(request, parent, editor, { canRead: true, canEdit: true });
      const id = await stored(request, admin, parent);
      expect((await call(request, editor, 'DELETE', `${ATTACHMENTS}/${id}`)).status).toBe(204);
    });

    test('listing needs both filters', async ({ request }) => {
      const parent = await newParent(request);
      const onlyCollection = await call(request, admin, 'GET', `${ATTACHMENTS}?filter[collection]=${parent.collection}`);
      expect(onlyCollection.status, show(onlyCollection)).toBe(400);
      const none = await call(request, admin, 'GET', ATTACHMENTS);
      expect(none.status, show(none)).toBe(400);
    });

    test("another tenant's attachment is 404", async ({ request }) => {
      const other = need(tenantB, 'needs TENANT_B_BASE_URL and TENANT_B_TOKEN');
      const parent = await newParent(request);
      const id = await stored(request, admin, parent);
      expectError(await call(request, other, 'GET', `${ATTACHMENTS}/${id}`), 404, 'NOT_FOUND');
      expectError(await downloadLink(request, other, id), 404, 'NOT_FOUND');
      expectError(await call(request, other, 'DELETE', `${ATTACHMENTS}/${id}`), 404, 'NOT_FOUND');
    });

    test('/api/attachments is not a route', async ({ request }) => {
      const old = await call(request, admin, 'GET', '/api/attachments');
      expect(old.status, show(old)).toBe(404);
    });

    test('anonymous is 401', async ({ request }) => {
      const parent = await newParent(request);
      expect((await list(request, anonymous, parent)).status).toBe(401);
    });
  });

  test.describe('limits', () => {
    test.afterEach(async ({ request }) => {
      for (const key of ['files.max-upload-bytes', 'files.max-attachments-per-record', 'files.allowed-types']) {
        await clearTenantValue(request, admin, key);
      }
    });

    test("a file over the tenant's size limit is 422 ATTACHMENT_TOO_LARGE", async ({ request }) => {
      const parent = await newParent(request);
      await setTenantValue(request, admin, 'files.max-upload-bytes', 64);
      const error = expectError(await createAttachment(request, admin, parent, PNG), 422, 'ATTACHMENT_TOO_LARGE', '/data/attributes/size');
      expect(error.meta).toMatchObject({ limit: 64 });
    });

    test('the platform ceiling caps a larger tenant value', async ({ request }) => {
      const parent = await newParent(request);
      await platformSet(request, 'files.max-upload-bytes-ceiling', 64);
      await setTenantValue(request, admin, 'files.max-upload-bytes', 1_000_000);
      const error = expectError(await createAttachment(request, admin, parent, PNG), 422, 'ATTACHMENT_TOO_LARGE', '/data/attributes/size');
      expect(error.meta).toMatchObject({ limit: 64 });
    });

    test('the per-record count is 422 ATTACHMENT_LIMIT_REACHED', async ({ request }) => {
      const parent = await newParent(request);
      await setTenantValue(request, admin, 'files.max-attachments-per-record', 1);
      await stored(request, admin, parent);
      expectError(await createAttachment(request, admin, parent, PNG), 422, 'ATTACHMENT_LIMIT_REACHED');
    });

    test('the tenant byte budget is 422 FILES_STORAGE_FULL and a tenant admin cannot raise it', async ({ request }) => {
      const parent = await newParent(request);
      const raised = await writeTenantValue(request, admin, 'files.max-tenant-bytes', 10 ** 12);
      expect(raised.status, show(raised)).toBe(403);
      await platformSet(request, 'files.max-tenant-bytes', 1);
      expectError(await createAttachment(request, admin, parent, PNG), 422, 'FILES_STORAGE_FULL');
    });
  });

  test.describe('types', () => {
    test.afterEach(async ({ request }) => {
      await clearTenantValue(request, admin, 'files.allowed-types');
    });

    test('a declared type outside the allow-list is 422 at create', async ({ request }) => {
      const parent = await newParent(request);
      await setTenantValue(request, admin, 'files.allowed-types', ['application/pdf']);
      expectError(await createAttachment(request, admin, parent, PNG), 422, 'ATTACHMENT_TYPE_NOT_ALLOWED', '/data/attributes/declaredType');
    });

    test('bytes that sniff outside the allow-list are refused at completion and removed', async ({ request }) => {
      const parent = await newParent(request);
      for (const bytes of [HTML, EXE]) {
        const created = await createAttachment(request, admin, parent, bytes, { name: 'notes.txt', declaredType: 'text/plain' });
        expect(created.status, show(created)).toBe(201);
        const id = String(resourceOf(created).id);
        expect(await put(request, uploadOf(created), bytes)).toBe(200);
        const refused = expectError(await complete(request, admin, id), 422, 'ATTACHMENT_TYPE_NOT_ALLOWED');
        expect(refused.meta).toHaveProperty('sniffedType');
        expectError(await call(request, admin, 'GET', `${ATTACHMENTS}/${id}`), 404, 'NOT_FOUND');
      }
    });

    test('contentType is the sniffed type and declaredType the claim', async ({ request }) => {
      const parent = await newParent(request);
      const id = await stored(request, admin, parent, PNG, { name: 'picture.jpg', declaredType: 'image/jpeg' });
      const read = await call(request, admin, 'GET', `${ATTACHMENTS}/${id}`);
      expect(resourceOf(read).attributes).toMatchObject({ contentType: 'image/png', declaredType: 'image/jpeg' });
    });

    test('the allow-list never takes html, svg or */*', async ({ request }) => {
      // `*/*` is not a media type the value's grammar admits (its pattern wants a type token), so
      // it is refused by the schema at its entry before the never-allowed check reads it.
      const cases: [string[], number, string][] = [
        [['text/html'], 0, 'FILES_TYPE_NEVER_ALLOWED'],
        [['image/svg+xml'], 0, 'FILES_TYPE_NEVER_ALLOWED'],
        [['*/*'], 0, 'pattern'],
        [['image/png', 'application/javascript'], 1, 'FILES_TYPE_NEVER_ALLOWED'],
      ];
      for (const [value, index, code] of cases) {
        const result = await writeTenantValue(request, admin, 'files.allowed-types', value);
        expectError(result, 400, code, `/data/attributes/value/${index}`);
      }
    });

    test('a wildcard that covers a never-allowed type is refused', async ({ request }) => {
      for (const wildcard of ['text/*', 'image/*', 'application/*', 'application/octet-stream']) {
        const result = await writeTenantValue(request, admin, 'files.allowed-types', [wildcard]);
        expectError(result, 400, 'FILES_TYPE_NEVER_ALLOWED', '/data/attributes/value/0');
      }
      const video = await writeTenantValue(request, admin, 'files.allowed-types', ['video/*', 'image/png']);
      expect([200, 201], show(video)).toContain(video.status);
    });
  });

  test.describe('download', () => {
    test('the link downloads the bytes as an attachment with the encoded name', async ({ request }) => {
      const parent = await newParent(request);
      const id = await stored(request, admin, parent, PNG, { name: 'résumé "final".png' });
      const issued = await downloadLink(request, admin, id);
      expect(issued.status, show(issued)).toBe(201);
      expectNoStore(issued);
      expect(resourceOf(issued).type).toBe('attachment-download-links');
      const response = await request.fetch(linkOf(issued), { failOnStatusCode: false, maxRedirects: 0 });
      expect(response.status()).toBe(200);
      expect(Buffer.from(await response.body()).equals(PNG)).toBe(true);
      expect(response.headers()['content-type']).toBe('image/png');
      const disposition = response.headers()['content-disposition'] ?? '';
      expect(disposition.startsWith('attachment;')).toBe(true);
      expect(disposition).toContain("filename*=UTF-8''r%C3%A9sum%C3%A9%20%22final%22.png");
      // The ASCII fallback keeps printable ASCII other than `"` and `\` and drops the rest.
      expect(disposition).toContain('filename="rsum final.png"');
      expect(disposition).not.toMatch(/filename="[^"]*"[^;]*"/);
    });

    test("the link is on the store's site, not the platform's", async ({ request }) => {
      const parent = await newParent(request);
      const id = await stored(request, admin, parent);
      const link = new URL(linkOf(await downloadLink(request, admin, id)));
      const site = (host: string): string => host.split('.').slice(-2).join('.');
      expect(site(link.hostname)).not.toBe(site(new URL(admin.base).hostname));
    });

    test('a link expires', async ({ request }) => {
      await platformSet(request, 'files.download-url-ttl-seconds', 10);
      const parent = await newParent(request);
      const id = await stored(request, admin, parent);
      const link = linkOf(await downloadLink(request, admin, id));
      await sleep(12_000);
      const response = await request.fetch(link, { failOnStatusCode: false, maxRedirects: 0 });
      expect(response.status()).toBe(403);
    });

    test('a PENDING attachment has no link', async ({ request }) => {
      const parent = await newParent(request);
      const created = await createAttachment(request, admin, parent, PNG);
      expectError(await downloadLink(request, admin, String(resourceOf(created).id)), 409, 'ATTACHMENT_NOT_STORED');
    });
  });

  test.describe('delete', () => {
    /** Issues a long link before the delete, then waits for the store to stop serving it. */
    async function linkGoesAway(request: Parameters<typeof parentRecord>[0], link: string): Promise<void> {
      const status = await until(
        async () => (await request.fetch(link, { failOnStatusCode: false, maxRedirects: 0 })).status(),
        (value) => value === 404,
        CLEANUP_WAIT_MS,
      );
      expect(status).toBe(404);
    }

    test('delete removes the row and the bytes', async ({ request }) => {
      await platformSet(request, 'files.upload-url-ttl-seconds', UPLOAD_TTL_SECONDS);
      await platformSet(request, 'files.download-url-ttl-seconds', 600);
      const parent = await newParent(request);
      const id = await stored(request, admin, parent);
      const link = linkOf(await downloadLink(request, admin, id));
      const removed = await call(request, admin, 'DELETE', `${ATTACHMENTS}/${id}`);
      expect(removed.status, show(removed)).toBe(204);
      expectNoStore(removed);
      expectError(await call(request, admin, 'GET', `${ATTACHMENTS}/${id}`), 404, 'NOT_FOUND');
      expect(resourcesOf(await list(request, admin, parent))).toEqual([]);
      await linkGoesAway(request, link);
    });

    test('deleting the record removes its attachments', async ({ request }) => {
      await platformSet(request, 'files.upload-url-ttl-seconds', UPLOAD_TTL_SECONDS);
      await platformSet(request, 'files.download-url-ttl-seconds', 600);
      const parent = await newParent(request);
      const id = await stored(request, admin, parent);
      const link = linkOf(await downloadLink(request, admin, id));
      const removed = await call(request, admin, 'DELETE', `/api/${parent.collection}/${parent.record}`);
      expect(removed.status, show(removed)).toBe(204);
      await linkGoesAway(request, link);
    });

    test("a deleted collection's attachments go by the sweep", async ({ request }) => {
      // The test stack seeds the sweep's schedule every minute (spec C17); CLEANUP_WAIT_MS covers it.
      await platformSet(request, 'files.upload-url-ttl-seconds', UPLOAD_TTL_SECONDS);
      await platformSet(request, 'files.download-url-ttl-seconds', 3600);
      const parent = await parentRecord(request);
      const id = await stored(request, admin, parent);
      const link = linkOf(await downloadLink(request, admin, id));
      await dropParent(request, parent);
      await linkGoesAway(request, link);
    });
  });
});
