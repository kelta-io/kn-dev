/**
 * Kelta Next suite for `acceptance/ui/shell/` (spec 11 Router, R1–R3, C1, C19): the
 * routes come from the tenant's `ui-routes` rows, and every seeded row renders.
 * Status: not yet run. Environment: see ../../support/ui.ts.
 */
import type { APIRequestContext } from '@playwright/test';
import { SLUG, api, expect, isRecord, requireSlices, tenantPath, test } from '../../support/ui';

interface RouteRow {
  readonly id: string;
  readonly name: string;
  readonly path: string;
  readonly title: string;
  readonly enabled: boolean;
  readonly kind: string;
  readonly permissions: readonly string[];
}

/** Every `ui-routes` row, all pages. */
async function routeRows(request: APIRequestContext): Promise<RouteRow[]> {
  const rows: RouteRow[] = [];
  let path: string | null = '/api/ui-routes?page[size]=200';
  while (path !== null) {
    const reply = await api(request, 'GET', path);
    expect(reply.status, reply.text.slice(0, 300)).toBe(200);
    for (const item of Array.isArray(reply.body.data) ? reply.body.data : []) {
      if (isRecord(item) && isRecord(item.attributes)) {
        const a = item.attributes;
        const target = isRecord(a.target) ? a.target : {};
        rows.push({
          id: String(item.id),
          name: String(a.name),
          path: String(a.path),
          title: String(a.title),
          enabled: a.enabled !== false,
          kind: String(target.kind ?? ''),
          permissions: Array.isArray(a.permissions) ? a.permissions.filter((permission): permission is string => typeof permission === 'string') : [],
        });
      }
    }
    const next = isRecord(reply.body.links) ? reply.body.links.next : undefined;
    path = typeof next === 'string' && next !== '' ? next.replace(/^.*?\/api\//, '/api/') : null;
  }
  return rows;
}

/** The caller's actual effective permission map is the route oracle (P1/11, P2/33 R1). */
async function heldPermissions(request: APIRequestContext): Promise<Record<string, unknown>> {
  const reply = await api(request, 'GET', '/api/me/permissions');
  expect(reply.status).toBe(200);
  const data = isRecord(reply.body.data) ? reply.body.data : {};
  const attributes = isRecord(data.attributes) ? data.attributes : {};
  const held = isRecord(attributes.systemPermissions) ? attributes.systemPermissions : {};
  expect(Object.keys(held).length, 'effective permissions').toBeGreaterThan(0);
  return held;
}

function mayOpen(row: RouteRow, held: Record<string, unknown>): boolean {
  return row.permissions.length === 0 || row.permissions.some(permission => held[permission] === true);
}

test.describe('Routes from data', () => {
  requireSlices('07');

  test('every seeded route renders under the workspace slug', async ({ page }) => {
    const rows = (await routeRows(page.request)).filter((row) => row.enabled && !row.path.includes(':'));
    const held = await heldPermissions(page.request);
    // Each route renders in about 1.6 s; Phase 3's seeds (45 static routes, 29 in Phase 2) took the
    // walk past the suite's 60 s test budget (gate 42976224571). The budget grows with the rows.
    test.setTimeout(30_000 + rows.length * 3_000);
    expect(rows.map((row) => row.name)).toEqual(expect.arrayContaining(['core.app.home', 'core.setup', 'core.collections']));
    for (const row of rows) {
      await page.goto(tenantPath(row.path === '/' ? '' : row.path));
      await expect(page, row.name).toHaveURL(new RegExp(`/${SLUG}(/|$)`));
      if (!mayOpen(row, held)) {
        await expect(page.getByTestId('not-found-page'), row.name).toBeVisible();
        continue;
      }
      await expect(page.getByTestId('not-found-page'), row.name).toHaveCount(0);
      // A page may hold several level-1 headings: a titled `kn.record-list` renders one, and the
      // approvals inbox has a page header and two lists (gate 42999834205, split).
      // The node tree (`core.org.nodes`, kn-dev spec p9/13 R6) is a `kn.tree`: a WAI-ARIA tree, no heading.
      await expect(page.getByRole('heading', { level: 1 }).or(page.getByRole('tree')).first(), row.name).toBeVisible();
    }
  });

  test('the workspace root and /app open the app home', async ({ page }) => {
    await page.goto(tenantPath(''));
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/app/home$`));
    await page.goto(tenantPath('/app'));
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/app/home$`));
  });

  test('an unknown path shows the not-found page', async ({ page }) => {
    await page.goto(tenantPath('/acc-p111-no-such-page/deeper'));
    await expect(page.getByTestId('not-found-page')).toBeVisible();
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/acc-p111-no-such-page/deeper$`));
  });

  test('every enabled seeded route renders without the unknown-component placeholder', async ({ page, data }) => {
    const collection = await data.titledCollection({canRead: true, canCreate: true});
    const record = await data.createRecord(collection, { title: 'Route check' });
    const firstId = async (resource: string): Promise<string> => {
      const reply = await api(page.request, 'GET', `/api/${resource}?page[size]=1`);
      return Array.isArray(reply.body.data) && isRecord(reply.body.data[0]) ? String(reply.body.data[0].id) : '';
    };
    const userId = await firstId('users');
    const profileId = await firstId('profiles');
    const componentId = await firstId('components');

    const rows = (await routeRows(page.request)).filter((row) => row.enabled && row.kind === 'component');
    const held = await heldPermissions(page.request);
    // `/app/views/:view` (slice p2/29) opens a view by name, and the package ships no app view: the
    // case makes one with a heading for `:view` and removes it afterwards.
    let view: { id: string; name: string } | undefined;
    if (rows.some((row) => row.path.includes(':view'))) {
      const name = `acc.route-check-${Date.now()}`;
      const made = await api(page.request, 'POST', '/api/ui-views', {
        data: {
          type: 'ui-views',
          attributes: {
            name,
            displayName: 'Route check',
            active: true,
            published: true,
            requiredPermission: null,
            definition: {
              schemaVersion: 1,
              state: {},
              sources: {},
              actions: {},
              nodes: [
                {
                  kind: 'component',
                  id: 'heading',
                  type: 'kn.page-header',
                  componentVersion: '1.0.0',
                  props: { title: 'Route check' },
                  slots: {},
                  events: {},
                },
              ],
            },
          },
        },
      });
      expect(made.status, 'create the route check view').toBe(201);
      view = { id: isRecord(made.body.data) ? String(made.body.data.id) : '', name };
    }
    try {
      for (const row of rows) {
        // Fill the seed's parameters (spec Seeded routes): a collection, then a record, a
        // collection id, a user id, a profile id or a component id for `:id`.
        const id = row.path.startsWith('/collections/')
          ? collection.id
          : row.path.startsWith('/users/')
            ? userId
            : row.path.startsWith('/profiles/')
              ? profileId
              : row.path.startsWith('/components/')
                ? componentId
                : record;
        const path = row.path
          .replace(':collection', collection.name)
          .replace(':id', id)
          .replace(':view', view?.name ?? '');
        await page.goto(tenantPath(path));
        if (!mayOpen(row, held)) {
          await expect(page.getByTestId('not-found-page'), row.name).toBeVisible();
          continue;
        }
        await expect(page.getByRole('heading', { level: 1 }).first(), row.name).toBeVisible();
        await expect(page.getByTestId('unknown-component'), row.name).toHaveCount(0);
        await expect(page.getByTestId('not-found-page'), row.name).toHaveCount(0);
        await expect(page.getByTestId('error-message'), row.name).toHaveCount(0);
      }
    } finally {
      if (view !== undefined) await api(page.request, 'DELETE', `/api/ui-views/${view.id}`);
    }
  });

  // The title is frozen in the milestone cohort. The case follows the stack's own schema: Phase 1
  // refuses every write, and slice p2/33 makes the rows writable to an admin.
  test('route rows are read-only', async ({ page }) => {
    const [row] = await routeRows(page.request);
    if (row === undefined) {
      throw new Error('no ui-routes rows');
    }
    const schema = await api(page.request, 'GET', '/api/collection-definitions/ui-routes');
    const definition = isRecord(schema.body.data) ? schema.body.data : {};
    const attributes = isRecord(definition.attributes) ? definition.attributes : {};
    const patched = await api(page.request, 'PATCH', `/api/ui-routes/${row.id}`, {
      data: { type: 'ui-routes', id: row.id, attributes: { title: row.title } },
    });
    const created = await api(page.request, 'POST', '/api/ui-routes', {
      data: { type: 'ui-routes', attributes: { name: 'acc.p111.route', path: '/acc-p111', area: 'app', chrome: 'app' } },
    });
    if (attributes.readOnly === false) {
      expect(patched.status).toBe(200);
      // `name` outside `tenant.` and a row without a target: the validator's refusal, not the 403.
      expect(created.status).toBe(400);
      return;
    }
    expect(patched.status).toBe(403);
    expect(patched.text).toContain('READ_ONLY_COLLECTION');
    expect(created.status).toBe(403);
  });

  test('the users pages list and open users', async ({ page }) => {
    await page.goto(tenantPath('/users'));
    const rows = page.getByTestId('data-table').locator('tbody tr');
    await expect(rows.first()).toBeVisible();

    await rows.first().click();
    await expect(page).toHaveURL(new RegExp(`/${SLUG}/users/[^/]+$`));
    await expect(page.getByTestId('field-values')).toBeVisible();
  });
});
