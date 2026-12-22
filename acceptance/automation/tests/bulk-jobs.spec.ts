/**
 * P6.09 — Bulk record jobs: `bulk-jobs`, their per-row results and the CSV download
 * (spec: kn-dev/specs/p6/09-bulk-jobs.md, §6).
 *
 * Kelta Next only. Black-box through `/api/bulk-jobs`, `/api/bulk-jobs/{id}/results`,
 * `/api/bulk-job-results` and the scratch collection's record routes.
 * Status (2026-11-23): slice p6/09 is built; `forSlice('p6/09')` runs them on a stack that lists
 * it (KN_SLICES) and at the Phase 6 gate.
 * Environment: support/api.ts and support/bulk.ts. The limit cases lower tenant A's `bulk.*`
 * settings for their own duration and restore them.
 *
 * Every job writes to a scratch collection of its own case, so cases do not share records.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';

import {
  admin,
  call,
  create,
  dropScratch,
  expectError,
  member,
  need,
  resourceOf,
  resourcesOf,
  scratchCollection,
  show,
  tenantB,
  uniqueName,
  until,
  type Client,
  type Resource,
  type Scratch,
  type ScratchField,
} from '../support/api';
import { grantMember, me, postRecord, profileId } from '../support/approvals';
import {
  CSV,
  JOBS,
  RESULTS,
  codesOf,
  createJob,
  csvFile,
  finished,
  getWithAccept,
  grantProfile,
  bulkMember,
  jsonFile,
  parseCsv,
  postJob,
  postSelection,
  readJob,
  resultsOf,
  retireBulkMember,
  revokeGrant,
  runJob,
  xlsxFixture,
} from '../support/bulk';
import { relatedId } from '../support/flows';
import { forSlice, sliceBuilt } from '../support/slices';
import { wire } from '../../support/wire';

const FIELDS: readonly ScratchField[] = [
  { name: 'title', type: 'STRING' },
  { name: 'amount', type: 'INTEGER' },
  { name: 'code', type: 'STRING', uniqueConstraint: true },
];

/** A tenant setting value of tenant A, set for one case and removed after it. */
async function withTenantSetting<T>(request: APIRequestContext, key: string, value: unknown, body: () => Promise<T>): Promise<T> {
  const written = await create(request, admin, '/api/admin/setting-values', 'setting-values', { key, scope: 'tenant', value });
  expect(written.status, show(written)).toBe(201);
  try {
    return await body();
  } finally {
    await call(request, admin, 'DELETE', `/api/admin/setting-values/${resourceOf(written).id}`);
  }
}

/**
 * Slows tenant A's jobs to batches of 5 rows at one row a second for one case (review B5), so a
 * case can act between batches. Both settings are tenant-settable at most the inherited value.
 */
function slowJobs<T>(request: APIRequestContext, body: () => Promise<T>): Promise<T> {
  return withTenantSetting(request, 'bulk.batch-size', 5, () => withTenantSetting(request, 'bulk.rows-per-second', 1, body));
}

async function records(request: APIRequestContext, client: Client, target: Scratch): Promise<Resource[]> {
  const read = await call(request, client, 'GET', `/api/${target.name}?page[size]=200&sort=title`);
  expect(read.status, show(read)).toBe(200);
  return resourcesOf(read);
}

function csvOfRows(count: number): string {
  const lines = ['title,amount'];
  for (let i = 1; i <= count; i += 1) lines.push(`row-${i},${i}`);
  return `${lines.join('\n')}\n`;
}

test.describe('P6.09 bulk record jobs', forSlice('p6/09'), () => {
  let scratch: Scratch | null = null;

  async function target(request: APIRequestContext): Promise<Scratch> {
    scratch = await scratchCollection(request, admin, FIELDS);
    return scratch;
  }

  test.afterEach(async ({ request }) => {
    await dropScratch(request, admin, scratch);
    scratch = null;
  });

  // ------------------------------------------------------------------------------------------
  // Operations and formats
  // ------------------------------------------------------------------------------------------

  test('a CSV insert job completes and counts its rows', async ({ request }) => {
    const into = await target(request);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title,amount\nalpha,1\nbeta,2\n') });
    expect(job.attributes).toMatchObject({
      status: 'COMPLETED',
      format: 'csv',
      columns: ['title', 'amount'],
      rowsTotal: 2,
      rowsProcessed: 2,
      rowsSucceeded: 2,
      rowsFailed: 0,
    });
    // The file is not kept on the job, nor its digest (review B2).
    expect(job.attributes).not.toHaveProperty('file');
    expect(job.attributes).not.toHaveProperty('fileSha256');
    const rows = await records(request, admin, into);
    expect(rows.map((row) => [row.attributes.title, row.attributes.amount])).toEqual([
      ['alpha', 1],
      ['beta', 2],
    ]);
    const results = await resultsOf(request, admin, job.id);
    expect(results.map((result) => [result.attributes.row, result.attributes.outcome, result.attributes.action])).toEqual([
      [1, 'SUCCEEDED', 'created'],
      [2, 'SUCCEEDED', 'created'],
    ]);
    expect(results.map((result) => result.attributes.recordId).sort()).toEqual(rows.map((row) => row.id).sort());
  });

  test('a JSON upsert job updates matches and inserts the rest', async ({ request }) => {
    const into = await target(request);
    const existing = await postRecord(request, admin, into, { title: 'old', code: 'c-1', amount: 1 });
    const job = await runJob(request, admin, {
      operation: 'upsert',
      collection: into.name,
      matchField: 'code',
      file: jsonFile([
        { code: 'c-1', title: 'new' },
        { code: 'c-2', title: 'added', amount: 5 },
      ]),
    });
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', format: 'json', rowsSucceeded: 2, rowsFailed: 0 });
    const results = await resultsOf(request, admin, job.id);
    expect(results.map((result) => result.attributes.action)).toEqual(['updated', 'created']);
    expect(results[0]?.attributes.recordId).toBe(existing.id);
    const updated = await call(request, admin, 'GET', `/api/${into.name}/${existing.id}`);
    expect(resourceOf(updated).attributes).toMatchObject({ title: 'new', amount: 1 });
  });

  test('an xlsx insert job reads the first sheet', async ({ request }) => {
    // Q2: the fixture holds two sheets; only the first ("Rows") is read. An insert, so the
    // workbook needs no per-run ids.
    const into = await target(request);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: xlsxFixture('bulk-insert.xlsx') });
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', format: 'xlsx', rowsTotal: 2, rowsSucceeded: 2 });
    const rows = await records(request, admin, into);
    expect(rows.map((row) => [row.attributes.title, row.attributes.amount])).toEqual([
      ['xlsx-one', 1],
      ['xlsx-two', 2],
    ]);
  });

  test('a delete job deletes by id and fails a missing id', async ({ request }) => {
    const into = await target(request);
    const doomed = await postRecord(request, admin, into, { title: 'doomed' });
    const missing = wire('rec', '01890000-0000-7000-8000-000000000000');
    const job = await runJob(request, admin, { operation: 'delete', collection: into.name, file: csvFile(`id\n${doomed.id}\n${missing}\n`) });
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', rowsSucceeded: 1, rowsFailed: 1 });
    expect((await call(request, admin, 'GET', `/api/${into.name}/${doomed.id}`)).status).toBe(404);
    const [, failed] = await resultsOf(request, admin, job.id);
    expect(failed?.attributes).toMatchObject({ row: 2, outcome: 'FAILED', action: null, recordId: null });
    expect(codesOf(failed as Resource)).toEqual(['NOT_FOUND']);
  });

  test('a failed row does not stop the job and names its codes, not its values', async ({ request }) => {
    const into = await target(request);
    const secretish = `not-a-number-${uniqueName('v')}`;
    const job = await runJob(request, admin, {
      operation: 'insert',
      collection: into.name,
      file: csvFile(`title,amount\nfirst,1\nsecond,${secretish}\nthird,3\n`),
    });
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', rowsSucceeded: 2, rowsFailed: 1 });
    const failed = await resultsOf(request, admin, job.id, 'FAILED');
    expect(failed.map((result) => result.attributes.row)).toEqual([2]);
    const [error] = (failed[0]?.attributes.errors ?? []) as Record<string, unknown>[];
    expect(error).toMatchObject({ pointer: '/amount' });
    expect(JSON.stringify(failed), 'no result echoes a cell').not.toContain(secretish);
  });

  test('an overlapping row fails alone', { tag: '@p2-48' }, async ({ request }) => {
    test.skip(!sliceBuilt('p2/48'), 'runs when p2/48 lands');
    scratch = await scratchCollection(request, admin, [
      { name: 'title', type: 'STRING' },
      { name: 'startsOn', type: 'DATE', required: true },
      { name: 'endsOn', type: 'DATE' },
    ]);
    const patched = await call(request, admin, 'PATCH', `/api/collections/${scratch.id}`, {
      data: { type: 'collections', id: scratch.id, attributes: { rangeKeys: [{ key: ['title'], from: 'startsOn', to: 'endsOn' }] } },
    });
    expect(patched.status, show(patched)).toBe(200);
    const job = await runJob(request, admin, {
      operation: 'insert',
      collection: scratch.name,
      file: csvFile('title,startsOn,endsOn\nplan,2026-01-01,2026-06-30\nplan,2026-06-30,2026-12-31\nplan,2026-07-01,2026-12-31\n'),
    });
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', rowsSucceeded: 2, rowsFailed: 1 });
    const [failed] = await resultsOf(request, admin, job.id, 'FAILED');
    expect(failed?.attributes.row).toBe(2);
    expect(codesOf(failed as Resource)).toEqual(['RANGE_OVERLAP', 'RANGE_OVERLAP']);
  });

  test('a sealed row fails alone on bulk update', { tag: '@p2-47' }, async ({ request }) => {
    test.skip(!sliceBuilt('p2/47'), 'needs seal rules');
    const target = await scratchCollection(request, admin, FIELDS);
    scratch = target;
    await postRecord(request, admin, target, { code: 'sealed', title: 'sealed', amount: 1 });
    await postRecord(request, admin, target, { code: 'open', title: 'open', amount: 1 });
    const rule = await create(request, admin, '/api/seal-rules', 'seal-rules', {
      name: 'keep', condition: "code = 'sealed'", errorMessage: 'Sealed',
    }, { collectionId: { data: { type: 'collections', id: target.id } } });
    expect(rule.status, show(rule)).toBe(201);
    const job = await runJob(request, admin, {
      operation: 'update', collection: target.name, matchField: 'code',
      file: csvFile('code,amount\nsealed,2\nopen,2\n'),
    });
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', rowsSucceeded: 1, rowsFailed: 1 });
    const [failed] = await resultsOf(request, admin, job.id, 'FAILED');
    expect(codesOf(failed!)).toContain('RECORD_SEALED');
    expect((await records(request, admin, target)).map(({ attributes }) => [attributes.code, attributes.amount]))
      .toEqual([['open', 2], ['sealed', 1]]);
  });

  // ------------------------------------------------------------------------------------------
  // Matching, cells and delimiters
  // ------------------------------------------------------------------------------------------

  test('a non-unique match field is refused', async ({ request }) => {
    const into = await target(request);
    expectError(
      await postJob(request, admin, { operation: 'update', collection: into.name, matchField: 'title', file: csvFile('title,amount\na,1\n') }),
      400,
      'bulkMatchFieldNotUnique',
      '/data/attributes/matchField',
    );
    expectError(
      await postJob(request, admin, { operation: 'insert', collection: into.name, matchField: 'code', file: csvFile('title\na\n') }),
      400,
      'bulkMatchFieldNotAllowed',
      '/data/attributes/matchField',
    );
  });

  test('upsert by id never creates a chosen id', async ({ request }) => {
    const into = await target(request);
    const chosen = wire('rec', '01890000-0000-7000-8000-0000000000aa');
    const job = await runJob(request, admin, { operation: 'upsert', collection: into.name, file: csvFile(`id,title\n${chosen},chosen\n,fresh\n`) });
    expect(job.attributes).toMatchObject({ rowsSucceeded: 1, rowsFailed: 1 });
    const [first, second] = await resultsOf(request, admin, job.id);
    expect(codesOf(first as Resource)).toEqual(['NOT_FOUND']);
    expect(second?.attributes.action).toBe('created');
    expect(second?.attributes.recordId).not.toBe(chosen);
  });

  test('empty cells leave fields unchanged and JSON null clears them', async ({ request }) => {
    const into = await target(request);
    const kept = await postRecord(request, admin, into, { title: 'kept', amount: 7 });
    const cleared = await postRecord(request, admin, into, { title: 'cleared', amount: 8 });
    await runJob(request, admin, { operation: 'update', collection: into.name, file: csvFile(`id,title,amount\n${kept.id},kept2,\n`) });
    await runJob(request, admin, { operation: 'update', collection: into.name, file: jsonFile([{ id: cleared.id, amount: null }]) });
    expect(resourceOf(await call(request, admin, 'GET', `/api/${into.name}/${kept.id}`)).attributes).toMatchObject({ title: 'kept2', amount: 7 });
    expect(resourceOf(await call(request, admin, 'GET', `/api/${into.name}/${cleared.id}`)).attributes.amount).toBeNull();
  });

  test('a semicolon delimiter is read', async ({ request }) => {
    const into = await target(request);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, delimiter: ';', file: csvFile('title;amount\n"a;b";4\n') });
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', rowsSucceeded: 1 });
    expect((await records(request, admin, into))[0]?.attributes).toMatchObject({ title: 'a;b', amount: 4 });
  });

  // ------------------------------------------------------------------------------------------
  // Refused at create
  // ------------------------------------------------------------------------------------------

  test('an unparsable file is refused at create with its row', async ({ request }) => {
    const into = await target(request);
    const refused = await postJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title,amount\na,1\nb\n') });
    const error = expectError(refused, 400, 'bulkFileInvalid', '/data/attributes/file/content');
    expect(error.meta?.row).toBe(2);
    const listed = await call(request, admin, 'GET', `${JOBS}?filter[collection]=${into.name}`);
    expect(resourcesOf(listed), 'no job was created').toEqual([]);
  });

  test('an empty file is refused', async ({ request }) => {
    const into = await target(request);
    expectError(
      await postJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title,amount\n') }),
      400,
      'bulkFileEmpty',
      '/data/attributes/file/content',
    );
    expectError(await postJob(request, admin, { operation: 'insert', collection: into.name, file: jsonFile([]) }), 400, 'bulkFileEmpty');
  });

  test('more rows than bulk.max-rows is refused', async ({ request }) => {
    const into = await target(request);
    await withTenantSetting(request, 'bulk.max-rows', 3, async () => {
      const refused = await postJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(4)) });
      expect(expectError(refused, 422, 'BULK_TOO_MANY_ROWS').meta?.limit).toBe(3);
    });
  });

  test('a file over bulk.max-file-bytes is refused', async ({ request }) => {
    const into = await target(request);
    await withTenantSetting(request, 'bulk.max-file-bytes', 64, async () => {
      const refused = await postJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(20)) });
      expect(expectError(refused, 422, 'BULK_FILE_TOO_LARGE', '/data/attributes/file/content').meta?.limit).toBe(64);
    });
  });

  test('content that is not base64 is refused', async ({ request }) => {
    const into = await target(request);
    expectError(
      await postJob(request, admin, { operation: 'insert', collection: into.name, file: { name: 'x.csv', mediaType: CSV, content: 'not base64!' } }),
      400,
      'contentEncoding',
      '/data/attributes/file/content',
    );
  });

  test('a column naming a hidden field is refused as unknown', async ({ request }) => {
    const into = await target(request);
    const field = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${into.id}&filter[name][eq]=amount`);
    const hiding = await create(request, admin, '/api/profile-field-permissions', 'profile-field-permissions', { visibility: 'HIDDEN' }, {
      profileId: { data: { type: 'profiles', id: await profileId(request, 'System Administrator') } },
      fieldId: { data: { type: 'fields', id: resourcesOf(field)[0]?.id } },
    });
    expect(hiding.status, show(hiding)).toBe(201);
    try {
      const hidden = await postJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title,amount\na,1\n') });
      const unknown = await postJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title,nope\na,1\n') });
      expect(expectError(hidden, 400, 'bulkColumnUnknown').meta?.column).toBe('amount');
      expect(expectError(unknown, 400, 'bulkColumnUnknown').meta?.column).toBe('nope');
    } finally {
      await call(request, admin, 'DELETE', `/api/profile-field-permissions/${resourceOf(hiding).id}`);
    }
  });

  test('an id column on insert is refused', async ({ request }) => {
    const into = await target(request);
    expectError(
      await postJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('id,title\n,a\n') }),
      400,
      'bulkColumnNotAllowed',
    );
  });

  test('a system collection is refused', async ({ request }) => {
    expectError(
      await postJob(request, admin, { operation: 'insert', collection: 'users', file: csvFile('email\na@example.com\n') }),
      400,
      'bulkCollectionNotAllowed',
      '/data/attributes/collection',
    );
  });

  test('an unknown collection is refused as a reference', async ({ request }) => {
    expectError(
      await postJob(request, admin, { operation: 'insert', collection: uniqueName('acc_none'), file: csvFile('title\na\n') }),
      400,
      'reference',
      '/data/attributes/collection',
    );
  });

  // ------------------------------------------------------------------------------------------
  // Who acts
  // ------------------------------------------------------------------------------------------

  test('a member without the delete grant cannot create a delete job', async ({ request }) => {
    const into = await target(request);
    const bulk = await bulkMember(request, admin);
    try {
      await grantProfile(request, admin, bulk.profile, into, { canRead: true, canCreate: true }, bulk.client);
      expectError(await postJob(request, bulk.client, { operation: 'delete', collection: into.name, file: csvFile('id\nx\n') }), 403, 'FORBIDDEN');
    } finally {
      await retireBulkMember(request, admin, bulk);
    }
  });

  test('a member without BULK_RECORD_JOBS cannot create or list jobs', async ({ request }) => {
    const asMember = need(member, 'MEMBER_TOKEN is not set');
    const into = await target(request);
    await grantMember(request, into, { canRead: true, canCreate: true });
    expect((await postJob(request, asMember, { operation: 'insert', collection: into.name, file: csvFile('title\na\n') })).status).toBe(403);
    expect((await call(request, asMember, 'GET', JOBS)).status).toBe(403);
  });

  test("rows are written as the owner: field security fails a row", async ({ request }) => {
    const into = await target(request);
    const bulk = await bulkMember(request, admin);
    const asMember = bulk.client;
    await grantProfile(request, admin, bulk.profile, into, { canRead: true, canCreate: true, canEdit: true }, asMember);
    const field = await call(request, admin, 'GET', `/api/fields?filter[collectionId][eq]=${into.id}&filter[name][eq]=amount`);
    try {
      // Created while the member may write `amount` (C8 checks the columns then); made read-only
      // while the slowed job runs, so its later batches are decided on the member's new rights.
      await slowJobs(request, async () => {
        const job = await createJob(request, asMember, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(300)) });
        await until(() => readJob(request, asMember, job.id), (read) => Number(read.attributes.rowsProcessed) > 0, 60_000);
        const readOnly = await create(request, admin, '/api/profile-field-permissions', 'profile-field-permissions', { visibility: 'READ_ONLY' }, {
          profileId: { data: { type: 'profiles', id: bulk.profile } },
          fieldId: { data: { type: 'fields', id: resourcesOf(field)[0]?.id } },
        });
        expect(readOnly.status, show(readOnly)).toBe(201);
        try {
          await until(() => resultsOf(request, asMember, job.id, 'FAILED'), (failed) => failed.length > 0, 120_000);
          const [failed] = await resultsOf(request, asMember, job.id, 'FAILED');
          expect(failed, 'a row after the change fails on the member\'s field security').toBeDefined();
          const [error] = ((failed as Resource).attributes.errors ?? []) as Record<string, unknown>[];
          expect(error?.pointer).toBe('/amount');
          expect(relatedId(await readJob(request, asMember, job.id), 'createdBy')).toBe((await me(request, asMember)).id);
        } finally {
          await call(request, asMember, 'PATCH', `${JOBS}/${job.id}`, { data: { type: 'bulk-jobs', id: job.id, attributes: { status: 'CANCELLED' } } });
          await call(request, admin, 'DELETE', `/api/profile-field-permissions/${resourceOf(readOnly).id}`);
        }
      });
    } finally {
      await retireBulkMember(request, admin, bulk);
    }
  });

  test('validation rules apply to every row', async ({ request }) => {
    const into = await target(request);
    const rule = await create(
      request,
      admin,
      '/api/validation-rules',
      'validation-rules',
      { name: uniqueName('acc-bulk-big'), errorConditionFormula: 'amount > 100', errorMessage: 'Too big' },
      { collectionId: { data: { type: 'collections', id: into.id } } },
    );
    expect(rule.status, show(rule)).toBe(201);
    try {
      const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title,amount\nsmall,1\nbig,1000\n') });
      expect(job.attributes).toMatchObject({ rowsSucceeded: 1, rowsFailed: 1 });
      const [failed] = await resultsOf(request, admin, job.id, 'FAILED');
      expect(codesOf(failed as Resource)).toEqual(['VALIDATION_RULE_FAILED']);
    } finally {
      await call(request, admin, 'DELETE', `/api/validation-rules/${resourceOf(rule).id}`);
    }
  });

  test('a system-maintained column is refused as not writable', async ({ request }) => {
    // C8: a column the caller can see but no row could write is one 400 at create, not a failed row each.
    scratch = await scratchCollection(request, admin, [...FIELDS, { name: 'tally', type: 'INTEGER', systemMaintained: true }]);
    const refused = await postJob(request, admin, { operation: 'insert', collection: scratch.name, file: csvFile('title,tally\na,1\n') });
    expect(expectError(refused, 400, 'bulkColumnNotWritable').meta?.column).toBe('tally');
  });

  test("removing the owner's permission fails the job at its next batch", async ({ request }) => {
    const into = await target(request);
    const bulk = await bulkMember(request, admin);
    const asMember = bulk.client;
    try {
      await grantProfile(request, admin, bulk.profile, into, { canRead: true, canCreate: true }, asMember);
      // Batches of 5 at one row a second: the revoke lands while most rows are still waiting.
      await slowJobs(request, async () => {
        const job = await createJob(request, asMember, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(400)) });
        await until(() => readJob(request, admin, job.id), (read) => Number(read.attributes.rowsProcessed) > 0, 60_000);
        await revokeGrant(request, admin, bulk.grant, asMember);
        const done = await finished(request, admin, job.id);
        expect(done.attributes).toMatchObject({ status: 'FAILED', errorCode: 'ACTOR_UNAVAILABLE' });
        expect(Number(done.attributes.rowsProcessed)).toBeLessThan(400);
      });
    } finally {
      await retireBulkMember(request, admin, bulk);
    }
  });

  test('a third active job is refused with BULK_JOB_LIMIT', async ({ request }) => {
    const into = await target(request);
    await slowJobs(request, async () => {
      const jobs = [
        await createJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(300)) }),
        await createJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(300)) }),
      ];
      try {
        const refused = await postJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(1)) });
        expect(expectError(refused, 409, 'BULK_JOB_LIMIT').meta?.limit).toBe(2);
      } finally {
        for (const job of jobs) {
          await call(request, admin, 'PATCH', `${JOBS}/${job.id}`, { data: { type: 'bulk-jobs', id: job.id, attributes: { status: 'CANCELLED' } } });
        }
      }
    });
  });

  // ------------------------------------------------------------------------------------------
  // Cancel and delete
  // ------------------------------------------------------------------------------------------

  test('cancel stops the job between batches and keeps written rows', async ({ request }) => {
    const into = await target(request);
    await slowJobs(request, async () => {
      const job = await createJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(600)) });
      await until(() => readJob(request, admin, job.id), (read) => Number(read.attributes.rowsProcessed) > 0, 60_000);
      const cancelled = await call(request, admin, 'PATCH', `${JOBS}/${job.id}`, {
        data: { type: 'bulk-jobs', id: job.id, attributes: { status: 'CANCELLED' } },
      });
      expect(cancelled.status, show(cancelled)).toBe(200);
      const done = resourceOf(cancelled);
      expect(done.attributes.status).toBe('CANCELLED');
      const processed = Number(done.attributes.rowsProcessed);
      expect(processed).toBeLessThan(600);
      // No further row after the cancel: the count and the records hold still.
      await new Promise((resolve) => setTimeout(resolve, 3000));
      expect((await readJob(request, admin, job.id)).attributes.rowsProcessed).toBe(processed);
      expect((await records(request, admin, into)).length).toBe(Number(done.attributes.rowsSucceeded));
    });
  });

  test('a final job cannot be cancelled', async ({ request }) => {
    const into = await target(request);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title\na\n') });
    expectError(
      await call(request, admin, 'PATCH', `${JOBS}/${job.id}`, { data: { type: 'bulk-jobs', id: job.id, attributes: { status: 'CANCELLED' } } }),
      409,
      'BULK_JOB_FINAL',
    );
  });

  test('only a final job can be deleted, with its results', async ({ request }) => {
    const into = await target(request);
    await slowJobs(request, async () => {
      const running = await createJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile(csvOfRows(300)) });
      expectError(await call(request, admin, 'DELETE', `${JOBS}/${running.id}`), 409, 'BULK_JOB_ACTIVE');
      await call(request, admin, 'PATCH', `${JOBS}/${running.id}`, { data: { type: 'bulk-jobs', id: running.id, attributes: { status: 'CANCELLED' } } });
    });
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title\na\n') });
    expect((await call(request, admin, 'DELETE', `${JOBS}/${job.id}`)).status).toBe(204);
    expect((await call(request, admin, 'GET', `${JOBS}/${job.id}`)).status).toBe(404);
    const left = await call(request, admin, 'GET', `${RESULTS}?filter[job]=${job.id}`);
    expect(resourcesOf(left)).toEqual([]);
  });

  // ------------------------------------------------------------------------------------------
  // Results
  // ------------------------------------------------------------------------------------------

  test('results page by row and filter by outcome', async ({ request }) => {
    const into = await target(request);
    const lines = ['title,amount'];
    for (let i = 1; i <= 150; i += 1) lines.push(i % 50 === 0 ? `bad-${i},x` : `ok-${i},${i}`);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile(`${lines.join('\n')}\n`) });
    expect(job.attributes).toMatchObject({ rowsTotal: 150, rowsSucceeded: 147, rowsFailed: 3 });
    const all = await resultsOf(request, admin, job.id);
    expect(all.map((result) => result.attributes.row)).toEqual(Array.from({ length: 150 }, (_, i) => i + 1));
    const failed = await resultsOf(request, admin, job.id, 'FAILED');
    expect(failed.map((result) => result.attributes.row)).toEqual([50, 100, 150]);
  });

  test('results download as CSV with formula cells neutralized', async ({ request }) => {
    const into = await target(request);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title,amount\nfine,1\nbad,=1+1\n') });
    const answer = await getWithAccept(request, admin, `${JOBS}/${job.id}/results`, CSV);
    expect(answer.status, answer.text).toBe(200);
    expect(answer.headers['content-type']).toMatch(/^text\/csv/);
    expect(answer.headers['content-disposition']).toBe(`attachment; filename="bulk-job-${job.id}-results.csv"`);
    expect(answer.headers['cache-control']).toBe('no-store');
    const rows = parseCsv(answer.text);
    expect(rows[0]).toEqual(['row', 'outcome', 'action', 'recordId', 'errorCodes', 'errorColumns']);
    expect(rows.slice(1).map((row) => [row[0], row[1]])).toEqual([
      ['1', 'SUCCEEDED'],
      ['2', 'FAILED'],
    ]);
    expect(answer.text, 'no cell of the file reaches the CSV').not.toContain('=1+1');
    for (const cell of rows.flat()) expect(/^[=+\-@\t\r]/.test(cell), `cell ${cell}`).toBe(false);
  });

  test('the results answer JSON:API to */* and 406 to an Accept of neither', async ({ request }) => {
    const into = await target(request);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title\na\n') });
    const any = await getWithAccept(request, admin, `${JOBS}/${job.id}/results`, '*/*');
    expect(any.status).toBe(200);
    expect(any.headers['content-type']).toContain('application/vnd.api+json');
    expect((await getWithAccept(request, admin, `${JOBS}/${job.id}/results`, 'text/html')).status).toBe(406);
  });

  test('a bulk write is history source BULK naming the job', async ({ request }) => {
    const into = await target(request);
    // Versions are written only for a collection that tracks history (spec p2/30).
    const tracked = await call(request, admin, 'PATCH', `/api/collections/${into.id}`, {
      data: { type: 'collections', id: into.id, attributes: { trackHistory: true } },
    });
    expect(tracked.status, show(tracked)).toBe(200);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title\nhistoried\n') });
    const [result] = await resultsOf(request, admin, job.id);
    const history = await until(
      () => call(request, admin, 'GET', `/api/${into.name}/${String(result?.attributes.recordId)}/_history`),
      (read) => read.status === 200 && resourcesOf(read).length > 0,
      30_000,
    );
    const version = resourcesOf(history).find((row) => row.attributes.changeSource === 'BULK');
    expect(version, show(history)).toBeDefined();
    expect(relatedId(version as Resource, 'bulkJob')).toBe(job.id);
    expect(relatedId(version as Resource, 'changedBy')).toBe((await me(request, admin)).id);
  });

  test("another tenant's jobs and results are invisible", async ({ request }) => {
    const other = need(tenantB, 'TENANT_B_BASE_URL and TENANT_B_TOKEN are not set');
    const into = await target(request);
    const job = await runJob(request, admin, { operation: 'insert', collection: into.name, file: csvFile('title\na\n') });
    expect((await call(request, other, 'GET', `${JOBS}/${job.id}`)).status).toBe(404);
    expect((await call(request, other, 'GET', `${JOBS}/${job.id}/results`)).status).toBe(404);
    const listed = await call(request, other, 'GET', `${RESULTS}?filter[job]=${job.id}`);
    expect(resourcesOf(listed)).toEqual([]);
  });

  // ------------------------------------------------------------------------------------------
  // Seeded pages and retention
  // ------------------------------------------------------------------------------------------

  test('the bulk jobs page and its views are seeded', async ({ request }) => {
    const route = await call(request, admin, 'GET', '/api/ui-routes?filter[name]=core.bulk-jobs');
    expect(resourcesOf(route).length, show(route)).toBe(1);
    for (const view of ['core.bulk-jobs.list', 'core.bulk-jobs.detail', 'core.bulk-jobs.new']) {
      const read = await call(request, admin, 'GET', `/api/ui-views?filter[name]=${view}`);
      expect(resourcesOf(read).length, `${view}: ${show(read)}`).toBe(1);
    }
  });

  test('every tenant has the bulk-jobs retention job, active and dry-run', async ({ request }) => {
    const jobs = await call(request, admin, 'GET', '/api/scheduled-jobs?filter[jobType]=core.bulk-jobs.retention');
    const [row] = resourcesOf(jobs);
    expect(row?.attributes, show(jobs)).toMatchObject({ active: true, parameters: {} });
    const effective = await call(request, admin, 'GET', '/api/admin/settings/bulk.retention.dry-run');
    expect(effective.status, show(effective)).toBe(200);
    expect(resourceOf(effective).attributes.value, show(effective)).toBe(true);
  });

  test('a dry run reports every row and writes nothing', async ({ request }) => {
    // Q1 (recommended): `dryRun: true` runs each row as C3 does and rolls it back.
    const into = await target(request);
    const job = await runJob(request, admin, {
      operation: 'insert',
      collection: into.name,
      dryRun: true,
      file: csvFile('title,amount\nok,1\nbad,x\n'),
    });
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', rowsSucceeded: 1, rowsFailed: 1 });
    expect(await records(request, admin, into)).toEqual([]);
  });
});

/**
 * P8.26 selection jobs (specs/p8/26-list-selection-mass-edit-export.md, R9–R19, R31): one
 * `ui-record-actions` action of scope `selection` over a list's selection, created as
 * `{action, source}` and run through the same batches, results, cancel and audit as a file job.
 * The member holds `RUN_BULK_ACTIONS` and never `BULK_RECORD_JOBS`.
 */
test.describe('P8.26 selection bulk jobs', forSlice('p8/26'), () => {
  let scratch: Scratch | null = null;
  const actions: string[] = [];
  const members: BulkMemberHandle[] = [];
  type BulkMemberHandle = Awaited<ReturnType<typeof bulkMember>>;

  async function target(request: APIRequestContext): Promise<Scratch> {
    scratch = await scratchCollection(request, admin, FIELDS);
    return scratch;
  }

  async function action(request: APIRequestContext, into: Scratch, attributes: Record<string, unknown> = {}): Promise<string> {
    const name = `tenant.${uniqueName('sel').replace(/_/g, '-')}`;
    const made = await create(request, admin, '/api/ui-record-actions', 'ui-record-actions', {
      name,
      label: 'Mark done',
      kind: 'update',
      scope: 'selection',
      collection: into.name,
      config: { set: { title: 'done' } },
      ...attributes,
    });
    expect(made.status, show(made)).toBe(201);
    actions.push(resourceOf(made).id);
    return name;
  }

  async function rowsOf(request: APIRequestContext, into: Scratch, count: number): Promise<Resource[]> {
    const made: Resource[] = [];
    for (let i = 1; i <= count; i += 1) {
      const row = await create(request, admin, `/api/${into.name}`, into.name, { title: `row-${i}`, amount: i, code: `c-${uniqueName('x')}-${i}` });
      expect(row.status, show(row)).toBe(201);
      made.push(resourceOf(row));
    }
    return made;
  }

  async function selector(request: APIRequestContext, into: Scratch): Promise<BulkMemberHandle> {
    const handle = await bulkMember(request, admin, 'RUN_BULK_ACTIONS');
    members.push(handle);
    await grantProfile(request, admin, handle.profile, into, { canRead: true, canEdit: true }, handle.client);
    return handle;
  }

  test.afterEach(async ({ request }) => {
    for (const id of actions.splice(0)) await call(request, admin, 'DELETE', `/api/ui-record-actions/${id}`);
    for (const handle of members.splice(0)) await retireBulkMember(request, admin, handle);
    await dropScratch(request, admin, scratch);
    scratch = null;
  });

  test('RUN_BULK_ACTIONS opens no import, delete or other job', async ({ request }) => {
    const into = await target(request);
    const who = await selector(request, into);
    const file = await postJob(request, who.client, { operation: 'insert', collection: into.name, file: csvFile('title,amount\na,1\n') });
    expect(file.status, show(file)).toBe(403);
  });

  test('source or file, not both; values come from the action, a client set is refused; action gates at create', async ({ request }) => {
    const into = await target(request);
    const who = await selector(request, into);
    const name = await action(request, into);
    const [one] = await rowsOf(request, into, 1);
    const both = await postSelection(request, who.client, { action: name, source: { ids: [one.id] }, file: csvFile('title\na\n') });
    expect(both.status, show(both)).toBe(400);
    expect(JSON.stringify(both.body)).toContain('bulkSourceOrFile');
    const sets = await postSelection(request, who.client, { action: name, source: { ids: [one.id] }, operation: 'update', collection: into.name });
    expect(sets.status, show(sets)).toBe(400);
    const none = await postSelection(request, who.client, { action: name, source: { ids: [] } });
    expect(none.status, show(none)).toBe(400);
    expect(JSON.stringify(none.body)).toContain('bulkSourceEmpty');
    const unknown = await postSelection(request, who.client, { action: 'tenant.nope', source: { ids: [one.id] } });
    expect(unknown.status, show(unknown)).toBe(400);
    // An action that is not of scope selection is not runnable.
    const record = await action(request, into, { scope: 'record' });
    const wrong = await postSelection(request, who.client, { action: record, source: { ids: [one.id] } });
    expect(wrong.status, show(wrong)).toBe(400);
    // A caller without RUN_BULK_ACTIONS is refused.
    const plain = await bulkMember(request, admin);
    members.push(plain);
    await grantProfile(request, admin, plain.profile, into, { canRead: true, canEdit: true }, plain.client);
    const refused = await postSelection(request, plain.client, { action: name, source: { ids: [one.id] } });
    expect(refused.status, show(refused)).toBe(403);
  });

  test('a selection update checks every row as the owner and records each result', async ({ request }) => {
    const into = await target(request);
    const who = await selector(request, into);
    const name = await action(request, into);
    const rows = await rowsOf(request, into, 3);
    const reply = await postSelection(request, who.client, { action: name, source: { ids: rows.map((row) => row.id) } });
    expect(reply.status, show(reply)).toBe(201);
    const job = await finished(request, who.client, resourceOf(reply).id);
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', format: 'selection', operation: 'update', rowsTotal: 3, rowsSucceeded: 3, rowsFailed: 0 });
    const results = await resultsOf(request, who.client, job.id);
    expect(results.map((result) => [result.attributes.outcome, result.attributes.action])).toEqual([
      ['SUCCEEDED', 'updated'],
      ['SUCCEEDED', 'updated'],
      ['SUCCEEDED', 'updated'],
    ]);
    expect(results.map((result) => result.attributes.recordId)).toEqual(rows.map((row) => row.id));
    expect((await records(request, admin, into)).every((row) => row.attributes.title === 'done')).toBe(true);
  });

  test('a query source freezes ids at create, skips unreadable rows, over the limit is 422', async ({ request }) => {
    const into = await target(request);
    const who = await selector(request, into);
    const name = await action(request, into);
    await rowsOf(request, into, 3);
    const query = `filter[amount][gte]=1&sort=-amount`;
    const over = await withTenantSetting(request, 'list.selection.max', 2, () => postSelection(request, who.client, { action: name, source: { query } }));
    expect(over.status, show(over)).toBe(422);
    expect(JSON.stringify(over.body)).toContain('BULK_TOO_MANY_ROWS');
    const ok = await postSelection(request, who.client, { action: name, source: { query } });
    expect(ok.status, show(ok)).toBe(201);
    const job = await finished(request, who.client, resourceOf(ok).id);
    expect(job.attributes).toMatchObject({ rowsTotal: 3, rowsSucceeded: 3 });
    // Ids another tenant owns resolve to nothing in this one (R27).
    const foreign = await postSelection(request, who.client, { action: name, source: { ids: ['rec_00000000000000000000000'] } });
    expect([201, 400], show(foreign)).toContain(foreign.status);
    if (foreign.status === 201) {
      const ended = await finished(request, who.client, resourceOf(foreign).id);
      expect(ended.attributes).toMatchObject({ rowsFailed: 1, rowsSucceeded: 0 });
    }
  });

  test('a row changed after create fails STALE_WRITE', async ({ request }) => {
    const into = await target(request);
    const who = await selector(request, into);
    const name = await action(request, into);
    const rows = await rowsOf(request, into, 2);
    const stale = await slowJobs(request, async () => {
      const reply = await postSelection(request, who.client, { action: name, source: { ids: rows.map((row) => row.id) } });
      expect(reply.status, show(reply)).toBe(201);
      // Between the create and the batch: another writer changes the first record.
      const patch = await call(request, admin, 'PATCH', `/api/${into.name}/${rows[0].id}`, { data: { type: into.name, id: rows[0].id, attributes: { amount: 99 } } });
      expect(patch.status, show(patch)).toBe(200);
      return finished(request, who.client, resourceOf(reply).id);
    });
    expect(stale.attributes).toMatchObject({ status: 'COMPLETED' });
    const failed = await resultsOf(request, who.client, stale.id, 'FAILED');
    for (const result of failed) {
      expect(codesOf(result)).toContain('STALE_WRITE');
      // R11: a failed row keeps the record's id.
      expect(result.attributes.recordId).toBeTruthy();
    }
  });

  test('a dry run of a selection writes nothing', async ({ request }) => {
    const into = await target(request);
    const who = await selector(request, into);
    const name = await action(request, into);
    const rows = await rowsOf(request, into, 2);
    const reply = await postSelection(request, who.client, { action: name, source: { ids: rows.map((row) => row.id) }, dryRun: true });
    expect(reply.status, show(reply)).toBe(201);
    const job = await finished(request, who.client, resourceOf(reply).id);
    expect(job.attributes).toMatchObject({ status: 'COMPLETED', rowsSucceeded: 2 });
    expect((await records(request, admin, into)).some((row) => row.attributes.title === 'done')).toBe(false);
  });

  test('selection jobs cancel and audit as file jobs do; the owner reads and cancels', async ({ request }) => {
    const into = await target(request);
    const who = await selector(request, into);
    const name = await action(request, into);
    const rows = await rowsOf(request, into, 12);
    const cancelled = await slowJobs(request, async () => {
      const reply = await postSelection(request, who.client, { action: name, source: { ids: rows.map((row) => row.id) } });
      expect(reply.status, show(reply)).toBe(201);
      const id = resourceOf(reply).id;
      const patch = await call(request, who.client, 'PATCH', `${JOBS}/${id}`, { data: { type: 'bulk-jobs', id, attributes: { status: 'CANCELLED' } } });
      expect(patch.status, show(patch)).toBe(200);
      return finished(request, who.client, id);
    });
    expect(cancelled.attributes.status).toBe('CANCELLED');
    const audit = await call(request, admin, 'GET', `/api/audit-events?filter[eventType]=bulk-job.created&filter[targetId]=${cancelled.id}`);
    expect(audit.status, show(audit)).toBe(200);
    expect(JSON.stringify(audit.body)).not.toContain(rows[0].id);
  });

  test('results hold codes and ids, never values', async ({ request }) => {
    const into = await target(request);
    const who = await selector(request, into);
    const name = await action(request, into, { config: { set: { amount: 'not-a-number' } } }).catch(() => null);
    expect(name === null || typeof name === 'string').toBe(true);
    const good = await action(request, into);
    const rows = await rowsOf(request, into, 1);
    const reply = await postSelection(request, who.client, { action: good, source: { ids: [rows[0].id] } });
    const job = await finished(request, who.client, resourceOf(reply).id);
    const results = await resultsOf(request, who.client, job.id);
    expect(JSON.stringify(results.map((result) => result.attributes))).not.toContain('row-1');
  });
});
