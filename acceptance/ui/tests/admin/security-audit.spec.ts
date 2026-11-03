/**
 * P2.11 — the security audit log and sign-in history pages (spec:
 * kn-dev/specs/p2/11-security-audit-log.md → Pages; R1, R2, C5). Both are `ui-routes` rows on the
 * shell's `kn.record-list` over the `audit-events` collection: `core.security-audit`
 * (`/security-audit`) and `core.login-history` (`/login-history`, fixed filter category
 * `sign-in`), newest first by `defaultSort`.
 *
 * Kelta Next only. Status (2026-11-02): written with the spec; not yet run. Every case is tagged
 * `@p2-11` and skips until slice p2/11 is built (`forSlice('p2/11')`, ../../support/slices.ts).
 * The admin's own sign-in in auth.setup.ts is the sign-in these pages show. Environment: see
 * ../../support/ui.ts.
 */
import { randomUUID } from 'node:crypto';
import { registerRunSecret } from '../../../api/support/run-secrets';
import type { Page, Response } from '@playwright/test';

import { STORAGE, WAITS, MEMBER, ADMIN, api, expect, isRecord, requireSlices, signInThroughForm, tenantPath, test } from '../../support/ui';
import { RecordListPage } from '../../support/pages';
import { forSlice } from '../../support/slices';

/** The first `GET /api/audit-events` list request the page sends after `open`. */
async function auditListRequest(page: Page, open: () => Promise<void>): Promise<Response> {
  const listed = page.waitForResponse(
    (response) =>
      response.request().method() === 'GET' && new URL(response.url()).pathname.endsWith('/api/audit-events'),
  );
  await open();
  return listed;
}

function rowsOf(body: unknown): Record<string, unknown>[] {
  if (!isRecord(body) || !Array.isArray(body.data)) {
    return [];
  }
  return body.data.filter(isRecord).map((row) => (isRecord(row.attributes) ? row.attributes : {}));
}

test.describe('Security audit pages', forSlice('p2/11'), () => {
  requireSlices();
  test.beforeEach(async ({ request, browser }) => {
    const agent = `kn-acceptance-p211-ui/${randomUUID()}`;
    const context = await browser.newContext({ userAgent: agent });
    const secrets: Promise<void>[] = [];
    try {
      const page = await context.newPage();
      page.on('response', response => {
        if (new URL(response.url()).pathname.endsWith('/token') && response.status() === 200) {
          secrets.push((async () => {
            const body: unknown = await response.json();
            if (isRecord(body)) for (const key of ['access_token', 'refresh_token', 'id_token']) {
              if (typeof body[key] === 'string' && body[key]) registerRunSecret(body[key]);
            }
          })());
        }
      });
      await signInThroughForm(page, ADMIN);
      await Promise.all(secrets);
      // This selected real sign-in, not an old seed/auth-setup row, is the UI's evidence.
      await expect.poll(async () => {
        const reply = await api(request, 'GET', `/api/audit-events?filter[eventType][eq]=sign-in.succeeded&filter[userAgent][eq]=${encodeURIComponent(agent)}&page[size]=1`);
        expect(reply.status).toBe(200);
        return rowsOf(reply.body).length;
      }, { timeout: 15_000 }).toBeGreaterThan(0);
    } finally { await context.close(); }
  });

  test('an admin reviews the security audit log', async ({ page }) => {
    // R1: newest first, paged; the list asks the API with the route's default sort
    const list = new RecordListPage(page, '/security-audit');
    const reply = await auditListRequest(page, () => list.goto());
    expect(reply.status()).toBe(200);
    const url = new URL(reply.url());
    expect(url.searchParams.get('sort')).toBe('-occurredAt');
    const rows = rowsOf(await reply.json());
    expect(rows.length, 'the admin has signed in at least once').toBeGreaterThan(0);
    await expect(list.rows.first()).toBeVisible();
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(/security audit log/i);
  });

  test('sign-in history lists only sign-ins', async ({ page }) => {
    // R2, spec Pages: fixedFilters category = sign-in, never shown as a control
    const list = new RecordListPage(page, '/login-history');
    const reply = await auditListRequest(page, () => list.goto());
    expect(reply.status()).toBe(200);
    const url = new URL(reply.url());
    expect(url.searchParams.get('filter[category][eq]')).toBe('sign-in');
    expect(url.searchParams.get('sort')).toBe('-occurredAt');
    const rows = rowsOf(await reply.json());
    expect(rows.length).toBeGreaterThan(0);
    for (const row of rows) {
      expect(row.category).toBe('sign-in');
    }
    await expect(page.getByTestId('filter-category')).toHaveCount(0);
    await expect(page.getByRole('heading', { level: 1 })).toHaveText(/sign-in history/i);
  });
});

test.describe('Security audit pages without MANAGE_USERS', forSlice('p2/11'), () => {
  requireSlices();
  test.use({ storageState: STORAGE.member });

  test('a member cannot open the security audit log', async ({ page }) => {
    // C5/current14: this required member fixture has neither MANAGE_USERS nor an audit Read object grant.
    if (MEMBER === null) throw new Error(WAITS.member);
    let asked = false;
    page.on('request', (request) => {
      if (new URL(request.url()).pathname.endsWith('/api/audit-events')) {
        asked = true;
      }
    });
    await page.goto(tenantPath('/security-audit'));
    await expect(page.getByTestId('not-found-page')).toBeVisible();
    await expect(page.getByTestId('data-table')).toHaveCount(0);
    expect(asked, 'the page never asks for the log').toBe(false);
  });
});
