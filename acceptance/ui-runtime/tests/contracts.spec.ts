/** Draft P2/29 contract: runs against real Next only after slice selection. */
import { forSlice } from '../support/slices';
import { api, attributes, createView, definition, dropView, expect, heading, name, object, render, required, resource, test, validate, type Json } from '../support/runtime';

test.describe('P2.29 view admission and validation', forSlice('p2/29'), () => {
  const owned = new Map<string, string[]>();
  test.afterEach(async ({ request }, info) => {
    for (const id of owned.get(info.testId) ?? []) await dropView(request, id);
    owned.delete(info.testId);
  });
  async function make(request: Parameters<typeof createView>[0], testId: string, def = definition(), extra: Json = {}) {
    const view = await createView(request, def, extra);
    owned.set(testId, [...(owned.get(testId) ?? []), view.id]);
    return view;
  }

  test('published authorized render is versioned JSON:API data with private no-store', async ({ request }, info) => {
    const def = definition();
    const view = await make(request, info.testId, def);
    const result = await render(request, view.name);
    expect(result.status).toBe(200);
    expect(result.headers['content-type']).toContain('application/vnd.api+json');
    expect(result.headers['cache-control']).toContain('no-store');
    expect(resource(result.body)).toMatchObject({ type: 'view-renders', id: view.name });
    expect(attributes(result.body)).toMatchObject({ contractVersion: 1, definition: def });
    expect(attributes(result.body).viewVersion).toBeDefined();
    expect(JSON.stringify(result.body)).not.toContain('propsSchema');
  });

  test('draft inactive missing and permission-denied views use the same private 404 envelope', async ({ request }, info) => {
    const draft = await make(request, info.testId, definition(), { published: false });
    const inactive = await make(request, info.testId, definition(), { active: false });
    const restricted = await make(request, info.testId, definition(), { requiredPermission: 'VIEW_SETUP' });
    const member = required('MEMBER_TOKEN');
    for (const key of [draft.name, inactive.name, restricted.name, name()]) {
      const reply = await render(request, key, member);
      expect(reply.status).toBe(404);
      expect(reply.body.data).toBeUndefined();
      expect(reply.body.errors).toEqual([{ status: '404', code: 'VIEW_NOT_FOUND', title: 'View not found' }]);
      expect(reply.headers['cache-control']).toContain('no-store');
    }
  });

  test('an unrestricted view renders directly for an ordinary member without setup access', async ({ request }, info) => {
    const view = await make(request, info.testId);
    const reply = await render(request, view.name, required('MEMBER_TOKEN'));
    expect(reply.status).toBe(200);
    expect(resource(reply.body).id).toBe(view.name);
    const author = await api(request, 'GET', `/api/ui-views/${view.id}`, undefined, { token: required('MEMBER_TOKEN') });
    expect([403, 404]).toContain(author.status);
    expect(author.body.data).toBeUndefined();
  });

  test('foreign tenant cannot render or author-read the owned view', async ({ request }, info) => {
    const view = await make(request, info.testId);
    const opts = { token: required('TENANT_B_TOKEN'), base: required('TENANT_B_API_BASE_URL') };
    const rendered = await api(request, 'GET', `/api/ui-views/${view.name}/render`, undefined, opts);
    expect(rendered.status).toBe(404);
    expect(rendered.body.data).toBeUndefined();
    const config = await api(request, 'GET', `/api/ui-views/${view.id}`, undefined, opts);
    expect(config.status).toBe(404);
  });

  test('member cannot create a view or invoke author validation', async ({ request }) => {
    const options = { token: required('MEMBER_TOKEN') };
    const create = await api(request, 'POST', '/api/ui-views', { data: { type: 'ui-views', attributes: {
      name: name(), displayName: 'Denied author', definition: definition(), published: true,
    } } }, options);
    expect(create.status).toBe(403);
    const check = await api(request, 'POST', '/api/ui-view-validations', { data: { type: 'view-validations', attributes: { definition: definition(), published: true } } }, options);
    expect(check.status).toBe(403);
  });

  const invalidDefinitions: ReadonlyArray<[string, () => Json, string]> = [
    ['unknown component', () => definition([{ ...heading(), type: 'missing.component' }]), '/nodes/0/type'],
    ['undeclared prop', () => definition([{ ...heading(), props: { title: 'Title', arbitrary: true } }]), '/nodes/0/props/arbitrary'],
    ['wrong prop type', () => definition([{ ...heading(), props: { title: 17 } }]), '/nodes/0/props/title'],
    ['duplicate node ID', () => definition([heading(), heading()]), '/nodes/1/id'],
    ['undeclared slot', () => definition([{ ...heading(), slots: { madeUp: [] } }]), '/nodes/0/slots/madeUp'],
    ['undeclared event', () => definition([{ ...heading(), events: { madeUp: ['run'] } }]), '/nodes/0/events/madeUp'],
    ['JS binding escape', () => definition([{ ...heading(), visible: { $eval: 'window.alert(1)' } }]), '/nodes/0/visible'],
    ['metadata URL action', () => ({ ...definition(), actions: { run: { kind: 'invoke', url: 'https://untrusted.invalid/api', headers: { Authorization: 'literal' } } } }), '/actions/run'],
    ['unknown contract major', () => ({ ...definition(), schemaVersion: 999 }), '/schemaVersion'],
  ];
  for (const [label, build, pointer] of invalidDefinitions) {
    test(`validation rejects ${label} with an exact diagnostic pointer`, async ({ request }) => {
      const result = await validate(request, build());
      expect(result.status).toBe(201);
      const attrs = attributes(result.body);
      expect(attrs.valid).toBe(false);
      expect(Array.isArray(attrs.diagnostics)).toBe(true);
      expect((attrs.diagnostics as unknown[]).filter(object).some(item => item.severity === 'error' && item.pointer === pointer)).toBe(true);
    });
  }

  test('incomplete draft diagnoses an undeclared source but publishing refuses it', async ({ request }, info) => {
    const def = definition([{ ...heading(), visible: { $source: 'missing', path: ['data'] } }]);
    const draft = await make(request, info.testId, def, { published: false });
    const result = await validate(request, def, false);
    expect(result.status).toBe(201);
    expect(attributes(result.body).diagnostics).toEqual(expect.arrayContaining([expect.objectContaining({ code: 'VIEW_SOURCE_UNRESOLVED' })]));
    const publish = await api(request, 'PATCH', `/api/ui-views/${draft.id}`, { data: { type: 'ui-views', id: draft.id, attributes: { published: true } } });
    expect(publish.status).toBe(422);
    expect((await render(request, draft.name)).status).toBe(404);
  });

  test('invalid definition PATCH leaves the original published definition intact', async ({ request }, info) => {
    const view = await make(request, info.testId);
    const before = await render(request, view.name);
    const bad = await api(request, 'PATCH', `/api/ui-views/${view.id}`, { data: { type: 'ui-views', id: view.id, attributes: { definition: definition([heading(), heading()]) } } });
    expect(bad.status).toBe(422);
    const after = await render(request, view.name);
    expect(after.status).toBe(200);
    expect(attributes(after.body)).toEqual(attributes(before.body));
  });

  test('source and node ceilings reject rather than silently dropping work', async ({ request }) => {
    // Default reviewed-settings fixture required by README; never claim this is an arbitrary tenant's ceiling.
    const sources = Object.fromEntries(Array.from({ length: 13 }, (_, i) => [`source${i}`, { kind: 'query', collection: 'users', select: ['id'], pageSize: 1 }]));
    const sourceResult = await validate(request, { ...definition(), sources });
    expect(sourceResult.status).toBe(201);
    expect(attributes(sourceResult.body).valid).toBe(false);
    const nodeResult = await validate(request, definition(Array.from({ length: 501 }, (_, i) => ({ ...heading(), id: `node${i}` }))));
    expect(nodeResult.status).toBe(201);
    expect(attributes(nodeResult.body).valid).toBe(false);
  });
});
