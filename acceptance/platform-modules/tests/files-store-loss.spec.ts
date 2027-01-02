/**
 * P8.44a: a file the store has lost is reported, never deleted (spec specs/p8/44-data-safety.md, R1,
 * R2). The case takes the object out of the test stack's MinIO (compose/minio.yaml), waits for the
 * sweep (every minute there), and puts it back. Status: written with the spec, not yet run.
 *
 * The object's address comes from a download link, because the API never shows the storage key. Run it
 * as files.spec.ts says: KN_PHASE=6 fixtures, one worker.
 */
import { createHash, createHmac } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';

import { admin, call, expectError, resourceOf, show, until } from '../support/api';
import { ATTACHMENTS, PNG, downloadLink, dropParent, linkOf, parentRecord, stored, type Parent } from '../support/files';
import { forSlice } from '../support/slices';

/** compose/minio.yaml's store user: a test literal, as acceptance/gate/fixtures.sh has it. */
const ACCESS_KEY = process.env.KN_GATE_FILES_STORE_ACCESS_KEY ?? 'kn-files-test';
const SECRET_KEY = process.env.KN_GATE_FILES_STORE_SECRET_KEY ?? 'kn-files-test-only-secret-0123456789';
const REGION = 'us-east-1';
const SWEEP_WAIT_MS = 200_000;

const sha256 = (data: string | Buffer): string => createHash('sha256').update(data).digest('hex');
const hmac = (key: string | Buffer, data: string): Buffer => createHmac('sha256', key).update(data).digest();

/** One S3 request on the object a presigned link names, signed with the store's own key (SigV4). */
async function object(request: APIRequestContext, method: 'PUT' | 'DELETE', link: string, body: Buffer = Buffer.alloc(0)): Promise<number> {
  const url = new URL(link);
  const time = new Date().toISOString().replace(/[-:]|\.\d{3}/g, '');
  const scope = `${time.slice(0, 8)}/${REGION}/s3/aws4_request`;
  const signed = 'host;x-amz-content-sha256;x-amz-date';
  const canonical = [method, url.pathname, '', `host:${url.host}`, `x-amz-content-sha256:${sha256(body)}`, `x-amz-date:${time}`, '', signed, sha256(body)].join('\n');
  const key = [REGION, 's3', 'aws4_request'].reduce(hmac, hmac(`AWS4${SECRET_KEY}`, time.slice(0, 8)));
  const signature = hmac(key, ['AWS4-HMAC-SHA256', time, scope, sha256(canonical)].join('\n')).toString('hex');
  const response = await request.fetch(`${url.origin}${url.pathname}`, {
    method,
    headers: {
      'x-amz-date': time,
      'x-amz-content-sha256': sha256(body),
      Authorization: `AWS4-HMAC-SHA256 Credential=${ACCESS_KEY}/${scope}, SignedHeaders=${signed}, Signature=${signature}`,
    },
    ...(method === 'PUT' ? { data: body } : {}),
    failOnStatusCode: false,
  });
  return response.status();
}

test.describe('P8.44a a lost file', forSlice('p8/44a'), () => {
  test('a file the store lost is kept and says so', async ({ request }) => {
    test.setTimeout(3 * SWEEP_WAIT_MS);
    const parent: Parent = await parentRecord(request);
    try {
      const id = await stored(request, admin, parent);
      const link = linkOf(await downloadLink(request, admin, id));
      const state = async (): Promise<Record<string, unknown>> => {
        const read = await call(request, admin, 'GET', `${ATTACHMENTS}/${id}`);
        expect(read.status, show(read)).toBe(200);
        return resourceOf(read).attributes;
      };

      expect(await object(request, 'DELETE', link)).toBe(204);
      const lost = await until(state, (now) => now.objectState === 'missing', SWEEP_WAIT_MS);
      expect(lost).toMatchObject({ status: 'STORED', objectState: 'missing' });
      expectError(await downloadLink(request, admin, id), 409, 'ATTACHMENT_UNAVAILABLE');

      expect(await object(request, 'PUT', link, PNG)).toBe(200);
      const back = await until(state, (now) => (now.objectState ?? null) === null, SWEEP_WAIT_MS);
      expect(back).toMatchObject({ status: 'STORED' });
      expect((await downloadLink(request, admin, id)).status).toBe(201);
    } finally {
      await dropParent(request, parent);
    }
  });
});
