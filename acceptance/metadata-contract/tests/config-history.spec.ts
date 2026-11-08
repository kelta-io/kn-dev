// Config history and the setup audit trail (kn-dev spec p2/19 R5–R8, C1; its annex §5, option A).
// Config edits go through the generic record API; the setup audit is a read of the same metadata
// history across config types. Kelta Next only.
import { randomUUID } from 'node:crypto';
import { expect, test, type APIRequestContext } from '@playwright/test';
import { call, isRecord, member, show, type ApiResult } from '../support/api';
import { forSlice } from '../support/slices';

const AUDIT = '/api/admin/config/audit';
const SETUP_HISTORY_REQUIRED = 'Reading the config needs the VIEW_SETUP permission';

interface Entry {
  readonly id: string;
  readonly attributes: Record<string, unknown>;
}

function entries(result: ApiResult): Entry[] {
  expect(result.status, show(result)).toBe(200);
  const data = Array.isArray(result.body.data) ? result.body.data : [];
  return data.filter(isRecord).map((row) => ({
    id: String(row.id),
    attributes: isRecord(row.attributes) ? row.attributes : {},
  }));
}

function nextLink(result: ApiResult): string | null {
  const links = isRecord(result.body.links) ? result.body.links : {};
  return typeof links.next === 'string' ? links.next : null;
}

/** The path and query of a `next` link, relative to the API base (`/api/…`). */
function relative(link: string): string {
  const url = new URL(link, 'http://base');
  const at = url.pathname.indexOf('/api/');
  return url.pathname.slice(at) + url.search;
}

function audit(filters: Record<string, string>): string {
  return `${AUDIT}?${new URLSearchParams(filters).toString()}`;
}

/** A disposable profile; the callback runs with its id, and it is deleted afterwards. */
async function withProfile(request: APIRequestContext, run: (id: string) => Promise<void>): Promise<void> {
  const name = `acc-p219-${randomUUID()}`;
  const made = await call(request, 'POST', '/api/profiles', {
    data: { type: 'profiles', attributes: { name, description: 'baseline' } },
  });
  expect(made.status, show(made)).toBe(201);
  const id = isRecord(made.body.data) ? String(made.body.data.id) : '';
  try {
    await run(id);
  } finally {
    const gone = await call(request, 'DELETE', `/api/profiles/${id}`);
    expect(gone.status, show(gone)).toBe(204);
  }
}

async function describe(request: APIRequestContext, id: string, text: string): Promise<void> {
  const patched = await call(request, 'PATCH', `/api/profiles/${id}`, {
    data: { type: 'profiles', id, attributes: { description: text } },
  });
  expect(patched.status, show(patched)).toBe(200);
}

test.describe('setup audit trail', forSlice('p2/19'), () => {
  test('every committed config write appears once, newest first, with its tracked fields', async ({ request }) => {
    await withProfile(request, async (id) => {
      await describe(request, id, 'changed');
      const rows = entries(
        await call(request, 'GET', audit({ 'filter[configType][eq]': 'profiles', 'filter[recordUUID][eq]': id })),
      );
      expect(rows.map((row) => row.attributes.version)).toEqual(['2', '1']);
      for (const row of rows) {
        expect(row.id.startsWith(`profiles/${id}/`)).toBe(true);
        expect(row.attributes.configType).toBe('profiles');
        expect(row.attributes.recordId).toBe(id);
        expect(typeof row.attributes.changedAt).toBe('string');
        expect(Array.isArray(row.attributes.changedFields)).toBe(true);
      }
      expect(rows[0]?.attributes.changedFields).toContain('description');
      expect(rows[1]?.attributes.operation).not.toBe(rows[0]?.attributes.operation);
    });
  });

  test('pages follow an opaque position bound to their filters, never an offset', async ({ request }) => {
    await withProfile(request, async (id) => {
      await describe(request, id, 'second');
      await describe(request, id, 'third');
      const filters = { 'filter[configType][eq]': 'profiles', 'filter[recordUUID][eq]': id, 'page[size]': '1' };
      const first = await call(request, 'GET', audit(filters));
      expect(entries(first).map((row) => row.attributes.version)).toEqual(['3']);
      const next = nextLink(first);
      expect(next).not.toBeNull();
      const position = new URL(next ?? '', 'http://base').searchParams.get('filter[before]') ?? '';
      expect(position).not.toBe('');
      const second = await call(request, 'GET', relative(next ?? ''));
      expect(entries(second).map((row) => row.attributes.version)).toEqual(['2']);

      const tampered = new URL(next ?? '', 'http://base');
      tampered.searchParams.set('filter[before]', `${position.slice(0, -1)}${position.endsWith('0') ? '1' : '0'}`);
      const refused = await call(request, 'GET', relative(tampered.toString()));
      expect(refused.status, show(refused)).toBe(400);

      const moved = new URL(next ?? '', 'http://base');
      moved.searchParams.set('filter[configType][eq]', 'ui-routes');
      expect((await call(request, 'GET', relative(moved.toString()))).status).toBe(400);

      const offset = await call(request, 'GET', audit({ ...filters, 'page[number]': '2' }));
      expect(offset.status, show(offset)).toBe(400);
    });
  });

  test('the range is bounded and the answer is never stored', async ({ request }) => {
    const now = Date.now();
    const ok = await call(
      request,
      'GET',
      audit({
        'filter[since]': new Date(now - 3_600_000).toISOString(),
        'filter[until]': new Date(now + 60_000).toISOString(),
      }),
    );
    expect(ok.status, show(ok)).toBe(200);
    // The edge's API header profile answers `no-store` for every API response.
    expect(ok.headers['cache-control']).toMatch(/no-store/);
    const meta = isRecord(ok.body.meta) ? ok.body.meta : {};
    expect(isRecord(meta.range)).toBe(true);

    const backwards = await call(
      request,
      'GET',
      audit({ 'filter[since]': new Date(now).toISOString(), 'filter[until]': new Date(now - 1000).toISOString() }),
    );
    expect(backwards.status, show(backwards)).toBe(400);

    const tooLong = await call(
      request,
      'GET',
      audit({
        'filter[since]': new Date(now - 400 * 86_400_000).toISOString(),
        'filter[until]': new Date(now).toISOString(),
      }),
    );
    expect(tooLong.status, show(tooLong)).toBe(400);
  });

  test('a revert is a new version, and older versions stay', async ({ request }) => {
    await withProfile(request, async (id) => {
      await describe(request, id, 'changed');
      const current = await call(request, 'GET', `/api/profiles/${id}`);
      const reverted = await fetchRevert(request, id, 1, current.headers.etag ?? '');
      expect(reverted.status, show(reverted)).toBe(201);
      const history = entries(await call(request, 'GET', `/api/profiles/${id}/_history`));
      expect(history.map((row) => row.attributes.versionNumber)).toEqual([3, 2, 1]);
      const after = await call(request, 'GET', `/api/profiles/${id}`);
      const attributes = isRecord(after.body.data) && isRecord(after.body.data.attributes) ? after.body.data.attributes : {};
      expect(attributes.description).toBe('baseline');
      const rows = entries(
        await call(request, 'GET', audit({ 'filter[configType][eq]': 'profiles', 'filter[recordUUID][eq]': id })),
      );
      expect(rows.map((row) => row.attributes.version)).toEqual(['3', '2', '1']);
    });
  });

  test('a user without VIEW_SETUP reads neither the audit nor config history', async ({ request }) => {
    if (!member) throw new Error('selected P2/19 gate requires MEMBER_TOKEN');
    const denied = await call(request, 'GET', AUDIT, undefined, member);
    expect(denied.status, show(denied)).toBe(403);
    expect(Object.hasOwn(denied.body, 'data')).toBe(false);

    // A config row the member may read: `ui-routes` and the other setup types need VIEW_SETUP to
    // read at all (spec p2/41), so their refusal would not be the history's.
    const rows = await call(request, 'GET', '/api/collections?page[size]=1', undefined, member);
    expect(rows.status, show(rows)).toBe(200);
    const row = Array.isArray(rows.body.data) && isRecord(rows.body.data[0]) ? rows.body.data[0] : {};
    const rowId = String(row.id ?? '');
    expect(rowId).not.toBe('');
    for (const path of [
      `/api/collections/${rowId}/_history`,
      `/api/collections/${rowId}/_history/1`,
      `/api/collections/${rowId}/_diff?fromVersion=1&toVersion=current`,
      '/api/collections/_history',
    ]) {
      const refused = await call(request, 'GET', path, undefined, member);
      expect(refused.status, `${path}: ${show(refused)}`).toBe(403);
      const errors = Array.isArray(refused.body.errors) ? refused.body.errors.filter(isRecord) : [];
      expect(errors[0]?.detail, path).toBe(SETUP_HISTORY_REQUIRED);
    }
  });
});

async function fetchRevert(request: APIRequestContext, id: string, version: number, etag: string): Promise<ApiResult> {
  const base = (process.env.API_BASE_URL ?? '').replace(/\/+$/, '');
  const token = process.env.API_TOKEN ?? '';
  const response = await request.fetch(`${base}/api/profiles/${id}/_revert`, {
    method: 'POST',
    headers: {
      Accept: 'application/vnd.api+json',
      'Content-Type': 'application/vnd.api+json',
      Authorization: `Bearer ${token}`,
      'If-Match': etag,
    },
    data: JSON.stringify({ data: { type: 'metadata-reverts', attributes: { version } } }),
    failOnStatusCode: false,
  });
  const text = await response.text();
  const parsed: unknown = text.trim() === '' ? {} : JSON.parse(text);
  return { status: response.status(), headers: response.headers(), text, body: isRecord(parsed) ? parsed : {} };
}
