/**
 * P8.10 — agent views: the saved views an admin offers to agents and a collection's record page
 * (kn-dev spec specs/p8/10-mcp-saved-views.md §6; inventory row `mcp.view-app`).
 *
 * Kelta Next suite. These are core's three reads as a person calls them (`GET /api/agent-views`,
 * `GET /api/agent-views/{name}`, `GET /api/agent-record-pages/{collection}`) and the `ui-views`
 * flag `offeredToAgents`. The delegated cases (R5, K3's delegated `renderUiView`) and kn-mcp's tools
 * are acceptance/platform-modules/tests/mcp-saved-views.spec.ts; the View is
 * mcp-saved-views-ui.spec.ts. kn-core's DB tests `authz_it::agent_views` prove R4 and R5 on the
 * proof statement.
 *
 * Every describe takes `forSlice('p8/10')`: skipped until the stack has built the slice. Every view
 * this file writes is named `acc.<prefix>-…` and deleted after; list cases look only at those.
 *
 * Environment: ../support/records.ts's; MEMBER_TOKEN (a Standard User) for the member cases.
 */
import { expect, test, type APIRequestContext } from '@playwright/test';
import {
  call,
  createNamedCollection,
  deleteCollection,
  expectError,
  isRecord,
  memberA,
  resourceOf,
  resourcesOf,
  show,
  tenantA,
  uniqueName,
  type ApiResult,
  type Client,
  type Resource,
  type UserCollection,
} from '../../support/records';
import { forSlice } from '../../support/slices';

type Json = Record<string, unknown>;

const RECORD_ROUTE = 'core.app.record';

function header(title: string): Json {
  return { kind: 'component', id: 'title', type: 'kn.page-header', componentVersion: '1.0.0', props: { title }, slots: {}, events: {} };
}

function definition(title: string, nodes: Json[] = [header(title)]): Json {
  return { schemaVersion: 1, state: {}, sources: {}, actions: {}, nodes };
}

/** A record page of `collection`: one `kn.page` with one `kn.record-detail`, `id` from the route. */
function recordPage(collection: string): Json {
  return definition('page', [{
    kind: 'component', id: 'page', type: 'kn.page', componentVersion: '1.1.0', props: {}, events: {},
    slots: { children: [{
      kind: 'component', id: 'record', type: 'kn.record-detail', componentVersion: '1.5.0',
      props: { collection, id: { $route: 'id' } }, slots: {}, events: {},
    }] },
  }]);
}

function attributesOf(result: ApiResult): Json {
  return resourceOf(result).attributes;
}

test.describe('P8.10 agent views', forSlice('p8/10'), () => {
  test.describe.configure({ mode: 'serial' });

  const prefix = uniqueName('p810').replace(/_/g, '-').toLowerCase();
  const views: string[] = [];
  const slots: string[] = [];
  let orders: UserCollection | null = null;

  const named = (rest: string): string => `acc.${prefix}-${rest}`;

  async function postView(request: APIRequestContext, name: string, extra: Json = {}): Promise<ApiResult> {
    const attributes: Json = {
      name,
      displayName: `View ${name}`,
      published: true,
      offeredToAgents: true,
      definition: definition(name),
      ...extra,
    };
    for (const [key, value] of Object.entries(attributes)) if (value === undefined) delete attributes[key];
    return call(request, tenantA, 'POST', '/api/ui-views', { body: { data: { type: 'ui-views', attributes } } });
  }

  async function view(request: APIRequestContext, name: string, extra: Json = {}): Promise<Resource> {
    const made = await postView(request, name, extra);
    expect(made.status, show(made)).toBe(201);
    const resource = resourceOf(made);
    views.push(resource.id);
    return resource;
  }

  async function ours(request: APIRequestContext, client: Client): Promise<Resource[]> {
    const found: Resource[] = [];
    let path: string | null = '/api/agent-views?page%5Bsize%5D=200';
    while (path !== null) {
      const page: ApiResult = await call(request, client, 'GET', path);
      expect(page.status, show(page)).toBe(200);
      found.push(...resourcesOf(page).filter((item) => item.id.startsWith(`acc.${prefix}-`)));
      const next = isRecord(page.body.links) ? page.body.links.next : null;
      path = typeof next === 'string' ? next.replace(/^.*?\/api\//, '/api/') : null;
    }
    return found;
  }

  test.beforeAll(async ({ request }) => {
    orders = await createNamedCollection(request, tenantA, `${prefix.replace(/-/g, '_')}_orders`, [{ name: 'title', type: 'STRING' }]);
  });

  test.afterAll(async ({ request }) => {
    for (const id of slots) await call(request, tenantA, 'DELETE', `/api/ui-slot-assignments/${id}`);
    for (const id of views) await call(request, tenantA, 'DELETE', `/api/ui-views/${id}`);
    if (orders !== null) await deleteCollection(request, tenantA, orders);
  });

  // R1, R2: the flag.

  test('offeredToAgents defaults false', async ({ request }) => {
    const made = await view(request, named('plain'), { offeredToAgents: undefined });
    expect(made.attributes.offeredToAgents).toBe(false);
    expectError(await call(request, tenantA, 'GET', `/api/agent-views/${named('plain')}`), 404, 'VIEW_NOT_FOUND');
  });

  test('a config plan carries offeredToAgents', async ({ request }) => {
    const items = [{ configType: 'ui-views', content: {
      name: named('planned'), displayName: 'Planned', published: true, offeredToAgents: true, definition: definition('planned'),
    } }];
    const planned = await call(request, tenantA, 'POST', '/api/admin/config/plans', { body: { data: { type: 'config-plans', attributes: { items } } } });
    expect(planned.status, show(planned)).toBe(200);
    expect(planned.text).toContain('offeredToAgents');
  });

  test('a setup view offered is VIEW_NOT_OFFERABLE', async ({ request }) => {
    const refused = await postView(request, named('setup'), { area: 'setup' });
    const error = expectError(refused, 422, 'VIEW_NOT_OFFERABLE');
    expect(error.source?.pointer).toBe('/data/attributes/offeredToAgents');
  });

  test('a watch view offered is VIEW_NOT_OFFERABLE', async ({ request }) => {
    const refused = await postView(request, named('watch'), { formFactor: 'watch' });
    const error = expectError(refused, 422, 'VIEW_NOT_OFFERABLE');
    expect(error.source?.pointer).toBe('/data/attributes/offeredToAgents');
  });

  // R6, K4, R18: one offered view.

  test('getAgentView answers the definition, params and routes', async ({ request }) => {
    const bound = definition('bound', [{ ...header('x'), props: { title: { $route: 'region' } } }]);
    await view(request, named('one'), { description: 'Deals by stage', definition: bound });
    const answer = await call(request, tenantA, 'GET', `/api/agent-views/${named('one')}`);
    expect(answer.status, show(answer)).toBe(200);
    const resource = resourceOf(answer);
    expect(resource.type).toBe('agent-views');
    expect(resource.id).toBe(named('one'));
    const attributes = resource.attributes;
    expect(attributes.contractVersion).toBe(1);
    expect(attributes.displayName).toBe(`View ${named('one')}`);
    expect(attributes.description).toBe('Deals by stage');
    expect(attributes.area).toBe('app');
    expect(attributes.definition).toEqual(bound);
    expect(attributes.params).toEqual(['region']);
    expect(attributes.contentHash).toMatch(/^[0-9a-f]{64}$/);
    const rendered = await call(request, tenantA, 'GET', `/api/ui-views/${named('one')}/render`);
    expect(attributes.contentHash).toBe((resourceOf(rendered).attributes as Json).contentHash);
  });

  test('routes holds only name and path of routes the manifest lists for the caller', async ({ request }) => {
    const routes = attributesOf(await call(request, tenantA, 'GET', `/api/agent-views/${named('one')}`)).routes as Json[];
    const manifest = await call(request, tenantA, 'GET', '/api/ui/manifest');
    expect(manifest.status, show(manifest)).toBe(200);
    const listed = new Map<string, string>();
    for (const item of (manifest.body.included as Json[] | undefined) ?? []) {
      const a = item.attributes as Json;
      if (item.type === 'ui-routes' && a.area === 'app') listed.set(String(a.name), String(a.path));
    }
    expect(routes.length).toBeGreaterThan(0);
    for (const route of routes) {
      expect(Object.keys(route).sort()).toEqual(['name', 'path']);
      expect(listed.get(String(route.name)), String(route.name)).toBe(route.path);
    }
    expect(routes.map((route) => route.name)).toContain(RECORD_ROUTE);
  });

  test('unknown, unpublished, inactive, unoffered and denied all answer the same 404', async ({ request }) => {
    const member = memberA;
    test.skip(member === null, 'needs MEMBER_TOKEN');
    await view(request, named('draft'), { published: false });
    await view(request, named('off'), { active: false });
    await view(request, named('gated'), { requiredPermission: 'MANAGE_USERS' });
    const missing = await call(request, member as Client, 'GET', `/api/agent-views/${named('missing')}`);
    expectError(missing, 404, 'VIEW_NOT_FOUND');
    const strip = (result: ApiResult) => (result.body.errors as Json[]).map(({ code, status, title, detail }) => ({ code, status, title, detail }));
    for (const name of ['draft', 'off', 'plain', 'gated']) {
      const refused = await call(request, member as Client, 'GET', `/api/agent-views/${named(name)}`);
      expectError(refused, 404, 'VIEW_NOT_FOUND');
      expect(strip(refused), name).toEqual(strip(missing));
    }
  });

  test('a query parameter is 400', async ({ request }) => {
    const refused = await call(request, tenantA, 'GET', `/api/agent-views/${named('one')}?include=x`);
    expect(refused.status, show(refused)).toBe(400);
  });

  test('Cache-Control is private, no-store', async ({ request }) => {
    for (const path of [`/api/agent-views/${named('one')}`, `/api/agent-views/${named('missing')}`, '/api/agent-views']) {
      const answer = await call(request, tenantA, 'GET', path);
      expect(answer.headers['cache-control'], path).toBe('private, no-store');
    }
  });

  // R7: the list.

  test('listAgentViews lists only admitted offered views, sorted', async ({ request }) => {
    await view(request, named('zeta'), { displayName: 'Alpha board' });
    await view(request, named('alpha'), { displayName: 'Zulu board' });
    const listed = await ours(request, tenantA);
    const names = listed.map((item) => item.id);
    expect(names).toContain(named('one'));
    expect(names).not.toContain(named('plain'));
    expect(names).not.toContain(named('draft'));
    expect(names).not.toContain(named('off'));
    expect(names.indexOf(named('zeta'))).toBeLessThan(names.indexOf(named('alpha')));
    const labels = listed.map((item) => String(item.attributes.displayName));
    expect(labels).toEqual([...labels].sort((a, b) => (a < b ? -1 : a > b ? 1 : 0)));
  });

  test('pages with page[after] and links.next', async ({ request }) => {
    const first = await call(request, tenantA, 'GET', '/api/agent-views?page%5Bsize%5D=1');
    expect(first.status, show(first)).toBe(200);
    expect(resourcesOf(first)).toHaveLength(1);
    const next = (first.body.links as Json).next;
    expect(typeof next, show(first)).toBe('string');
    expect(String(next)).toContain(`page[after]=${resourcesOf(first)[0]!.id}`);
    const second = await call(request, tenantA, 'GET', String(next).replace(/^.*?\/api\//, '/api/'));
    expect(second.status, show(second)).toBe(200);
    expect(resourcesOf(second)[0]?.id).not.toBe(resourcesOf(first)[0]!.id);
    expect((await call(request, tenantA, 'GET', '/api/agent-views?page%5Bsize%5D=0')).status).toBe(400);
  });

  test('no definition in the list', async ({ request }) => {
    for (const item of await ours(request, tenantA)) {
      expect(Object.keys(item.attributes).sort()).toEqual(['description', 'displayName', 'params']);
    }
  });

  // R8, K5: the record page.

  test('no assignment answers the default page from core.app.record\'s params', async ({ request }) => {
    const page = await call(request, tenantA, 'GET', `/api/agent-record-pages/${orders!.name}`);
    expect(page.status, show(page)).toBe(200);
    expect(resourceOf(page).type).toBe('agent-record-pages');
    const attributes = attributesOf(page);
    expect(attributes.page).toBe('default');
    expect(attributes.view).toBeNull();
    expect(attributes.params).toEqual(['id']);
    const route = await call(request, tenantA, 'GET', `/api/ui-routes?filter%5Bname%5D%5Beq%5D=${RECORD_ROUTE}`);
    const params = ((resourcesOf(route)[0]?.attributes.target as Json).params ?? {}) as Json;
    const nodes = (attributes.definition as Json).nodes as Json[];
    const detail = ((nodes[0]!.slots as Json).children as Json[])[0]!;
    expect(detail.type).toBe('kn.record-detail');
    expect(detail.props).toEqual({
      collection: orders!.name,
      id: { $route: 'id' },
      ...(params.routes === undefined ? {} : { routes: params.routes }),
      ...(params.actions === undefined ? {} : { actions: params.actions }),
      ...(params.slots === undefined ? {} : { slots: params.slots }),
    });
  });

  async function assign(request: APIRequestContext, name: string, target: string, profile?: string): Promise<void> {
    const made = await call(request, tenantA, 'POST', '/api/ui-slot-assignments', { body: { data: { type: 'ui-slot-assignments', attributes: {
      name, slot: 'detail.page', collection: orders!.name, target: { kind: 'view', ref: target }, ...(profile === undefined ? {} : { profile }),
    } } } });
    expect(made.status, show(made)).toBe(201);
    slots.push(resourceOf(made).id);
  }

  test('an unoffered assigned view is still the page', async ({ request }) => {
    await view(request, named('general'), { offeredToAgents: false, definition: recordPage(orders!.name) });
    await assign(request, `tenant.${prefix}-general`, named('general'));
    const attributes = attributesOf(await call(request, tenantA, 'GET', `/api/agent-record-pages/${orders!.name}`));
    expect(attributes.page).toBe('assigned');
    expect(attributes.view).toBe(named('general'));
  });

  test('the profile\'s assignment beats the no-profile one', async ({ request }) => {
    await view(request, named('admins'), { offeredToAgents: false, definition: recordPage(orders!.name) });
    await assign(request, `tenant.${prefix}-admins`, named('admins'), 'System Administrator');
    const attributes = attributesOf(await call(request, tenantA, 'GET', `/api/agent-record-pages/${orders!.name}`));
    expect(attributes.view).toBe(named('admins'));
  });

  test('an assignment whose view the caller cannot render falls to the next', async ({ request }) => {
    const member = memberA;
    test.skip(member === null, 'needs MEMBER_TOKEN');
    const profiles = await call(request, tenantA, 'GET', '/api/profiles?filter[name][eq]=Standard%20User');
    const grant = await call(request, tenantA, 'POST', '/api/profile-object-permissions', { body: { data: {
      type: 'profile-object-permissions', attributes: { canCreate: false, canRead: true, canEdit: false, canDelete: false },
      relationships: { profileId: { data: { type: 'profiles', id: resourcesOf(profiles)[0]!.id } }, collectionId: { data: { type: 'collections', id: orders!.id } } },
    } } });
    expect(grant.status, show(grant)).toBe(201);
    await view(request, named('members'), { offeredToAgents: false, requiredPermission: 'MANAGE_USERS', definition: recordPage(orders!.name) });
    await assign(request, `tenant.${prefix}-members`, named('members'), 'Standard User');
    let page = await call(request, member as Client, 'GET', `/api/agent-record-pages/${orders!.name}`);
    await expect.poll(async () => (page = await call(request, member as Client, 'GET', `/api/agent-record-pages/${orders!.name}`)).status, { timeout: 15_000 }).toBe(200);
    expect(attributesOf(page).view).toBe(named('general'));
  });

  test('a system collection is COLLECTION_NOT_FOUND', async ({ request }) => {
    expectError(await call(request, tenantA, 'GET', '/api/agent-record-pages/users'), 404, 'COLLECTION_NOT_FOUND');
    expectError(await call(request, tenantA, 'GET', `/api/agent-record-pages/${prefix.replace(/-/g, '_')}_missing`), 404, 'COLLECTION_NOT_FOUND');
  });
});
