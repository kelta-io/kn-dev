/**
 * P8.43 — Setup's links (spec specs/p8/43-setup-repair.md R16–R23): calendars can be edited, every
 * list and entry leads somewhere, and a tab is in the address. Status: written with the spec, not
 * yet run.
 */
import { randomUUID } from 'node:crypto';
import type { APIRequestContext } from '@playwright/test';
import { SetupHubPage } from '../../support/pages';
import { forSlice } from '../../support/slices';
import { api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';

type Row = Record<string, unknown>;
const attributesOf = (row: Row): Row => (isRecord(row.attributes) ? row.attributes : {});

async function all(request: APIRequestContext, path: string): Promise<readonly Row[]> {
  const rows: Row[] = [];
  for (let number = 1; ; number += 1) {
    const page = await api(request, 'GET', `${path}?page[size]=200&page[number]=${number}`);
    expect(page.status, `${path}: ${page.text.slice(0, 300)}`).toBe(200);
    const found = Array.isArray(page.body.data) ? page.body.data.filter(isRecord) : [];
    rows.push(...found);
    if (found.length < 200) return rows;
  }
}

/** Each `routes` prop of a list in a view definition. */
function listRoutes(node: unknown, found: Row[] = []): readonly Row[] {
  if (Array.isArray(node)) {
    for (const item of node) listRoutes(item, found);
  } else if (isRecord(node)) {
    if (node.type === 'kn.record-list' && isRecord(node.props) && isRecord(node.props.routes)) found.push(node.props.routes);
    for (const member of Object.values(node)) listRoutes(member, found);
  }
  return found;
}

test.describe("P8.43 Setup's links", forSlice('p8/43'), () => {
  requireSlices();

  test('a calendar is created, opened and changed in Setup', async ({ page, request }) => {
    const key = `acc-p843-${randomUUID().slice(0, 8)}`;
    try {
      await page.goto(tenantPath('/calendars'));
      await page.getByRole('link', { name: /^new$/i }).click();
      await expect(page).not.toHaveURL(/\/calendars$/);
      const form = page.getByTestId('record-form');
      await form.getByRole('textbox', { name: /^Key\b/ }).fill(key);
      await form.getByRole('textbox', { name: /^Display name/ }).fill(`Calendar ${key}`);
      await form.getByRole('textbox', { name: /^Time zone/ }).fill('Europe/London');
      await form.getByRole('button', { name: /^save$/i }).click();
      await expect
        .poll(async () => {
          const found = await api(request, 'GET', `/api/calendars?filter[key][eq]=${key}`);
          return Array.isArray(found.body.data) ? found.body.data.length : 0;
        })
        .toBe(1);

      // The list's row opens that calendar, not the list.
      await page.goto(tenantPath('/calendars'));
      await page.getByRole('link', { name: key }).first().click();
      await expect(page).not.toHaveURL(/\/calendars$/);
      await expect(page.getByRole('textbox', { name: /^Display name/ })).toHaveValue(`Calendar ${key}`);
      await page.getByRole('textbox', { name: /^Display name/ }).fill(`Renamed ${key}`);
      await page.getByRole('button', { name: /^save$/i }).click();
      await expect
        .poll(async () => {
          const found = await api(request, 'GET', `/api/calendars?filter[key][eq]=${key}`);
          const row = Array.isArray(found.body.data) ? found.body.data.find(isRecord) : undefined;
          return row === undefined ? undefined : attributesOf(row).displayName;
        })
        .toBe(`Renamed ${key}`);
    } finally {
      const found = await api(request, 'GET', `/api/calendars?filter[key][eq]=${key}`);
      for (const row of Array.isArray(found.body.data) ? found.body.data.filter(isRecord) : []) {
        expect((await api(request, 'DELETE', `/api/calendars/${String(row.id)}`)).status).toBe(204);
      }
    }
  });

  test('every calendar tab has a form for a new row', async ({ page }) => {
    for (const [tab, field] of [
      ['Work weeks', /^Effective from/],
      ['Days', /^Date\b/],
      ['Schedules', /^Unit\b/],
      ['Cutoffs', /^Anchor\b/],
    ] as const) {
      await page.goto(tenantPath('/calendars'));
      await page.getByRole('tab', { name: tab }).click();
      await page.getByRole('tabpanel').getByRole('link', { name: /^new$/i }).click();
      const form = page.getByTestId('record-form');
      await expect(form.getByLabel(field).first(), tab).toBeVisible();
      await expect(form.getByRole('button', { name: /^save$/i })).toBeVisible();
    }
  });

  test('cutoffs is a tab of Calendars and keeps its address', async ({ page }) => {
    await page.goto(tenantPath('/calendars'));
    await expect(page.getByRole('tab')).toHaveText(['Calendars', 'Work weeks', 'Days', 'Schedules', 'Cutoffs']);
    await page.goto(tenantPath('/calendars/cutoffs'));
    await expect(page.getByRole('link', { name: /^new$/i })).toBeVisible();
    await expect(page.getByTestId('error-message')).toHaveCount(0);
  });

  test('every route a packaged list names exists and is not the list', async ({ request }) => {
    const routes = new Set((await all(request, '/api/ui-routes')).map((row) => String(attributesOf(row).name)));
    // A tenant's own views start with `tenant.`; the rest came from a package.
    const packaged = (await all(request, '/api/ui-views')).filter(
      (row) => !String(attributesOf(row).name).startsWith('tenant.'),
    );
    expect(packaged.length).toBeGreaterThan(100);
    const dead: string[] = [];
    for (const view of packaged) {
      const { name, definition } = attributesOf(view);
      for (const named of listRoutes(definition)) {
        for (const [role, route] of Object.entries(named)) {
          if (typeof route !== 'string' || route === '') continue;
          if (!routes.has(route)) dead.push(`${String(name)}: ${role} names ${route}, which does not exist`);
          else if (role !== 'list' && route === named.list) dead.push(`${String(name)}: ${role} is the list, ${route}`);
        }
      }
    }
    expect(dead).toEqual([]);
  });

  test("every link on Setup's home page leads somewhere", async ({ page }) => {
    const hub = new SetupHubPage(page);
    await hub.goto();
    const links = hub.container.locator('a[data-testid^="setup-item-"]');
    await expect(links.first()).toBeVisible();
    const targets = await links.evaluateAll((items) =>
      items.map((item) => [item.textContent ?? '', item.getAttribute('href') ?? ''] as const),
    );
    expect(targets.length).toBeGreaterThan(30);
    expect(targets.filter(([, href]) => href === '' || href === '#' || href.includes('/:'))).toEqual([]);
  });

  test('a Setup tab is in the address', async ({ page }) => {
    await page.goto(tenantPath('/connectors'));
    await page.getByRole('tab', { name: 'Request log' }).click();
    await expect(page).toHaveURL(/[?&]tab=requests\b/);
    await page.reload();
    await expect(page.getByRole('tab', { name: 'Request log' })).toHaveAttribute('aria-selected', 'true');
    await page.goto(tenantPath('/connectors?tab=no-such-tab'));
    await expect(page.getByRole('tab', { name: 'Connectors' })).toHaveAttribute('aria-selected', 'true');
  });

  test("the four new entries open their type's editor", async ({ page }) => {
    const hub = new SetupHubPage(page);
    for (const [category, title, path, type] of [
      ['userInterface', 'Message templates', '/message-templates', 'message-templates'],
      ['userInterface', 'Record buttons', '/record-buttons', 'ui-record-actions'],
      ['dataModel', 'Shared picklists', '/shared-picklists', 'global-picklists'],
      ['automation', 'Decision tables', '/decision-tables', 'decision-tables'],
    ] as const) {
      await hub.goto();
      await page.getByTestId(`setup-category-${category}`).getByRole('link', { name: title, exact: true }).click();
      await expect(page).toHaveURL(new RegExp(`${path}$`));
      const editor = page.getByTestId('config-editor');
      await expect(editor).toHaveAttribute('data-config-type', type);
      await expect(editor.getByTestId('config-list')).toBeVisible();
      await editor.getByRole('link', { name: /^new$/i }).click();
      await expect(editor.getByTestId('config-form')).toBeVisible();
    }
  });
});
