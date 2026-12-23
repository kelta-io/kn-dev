/**
 * P8.33 `ui-view-templates` (specs/p8/33-page-templates.md, R1, R6, C1-C3): the config type's
 * natural key and name prefix, its permissions and quota, the checks of a template's shape, and
 * its export and apply. The seeded rows are read, never changed.
 */
import { expect, test } from '@playwright/test';
import { call, errorAtPointer, show, tenantA, uniqueName } from '../../support/collections';
import { member, resourceOf } from '../../support/tenancy';
import { forSlice } from '../../support/slices';

type Request = Parameters<typeof call>[0];

const attributesOf = (reply: Awaited<ReturnType<typeof call>>) =>
  (reply.body.data as { attributes: Record<string, unknown> }).attributes;

const nameOf = () => `tenant.${uniqueName('tpl').replace(/_/g, '-')}`;

const definition = (props: Record<string, unknown> = { collection: { $fill: 'collection' } }) => ({
  schemaVersion: 1,
  state: {},
  sources: {},
  actions: {},
  nodes: [
    { kind: 'component', id: 'records', type: 'kn.record-list', componentVersion: '1.7.0', props, slots: {}, events: {} },
  ],
});

test.describe('P8.33 ui-view-templates', forSlice('p8/33'), () => {
  const rows: string[] = [];
  test.afterEach(async ({ request }) => {
    for (const id of rows.splice(0)) await call(request, tenantA, 'DELETE', `/api/ui-view-templates/${id}`);
  });

  function post(request: Request, attributes: Record<string, unknown> = {}) {
    return call(request, tenantA, 'POST', '/api/ui-view-templates', {
      data: {
        type: 'ui-view-templates',
        attributes: { name: nameOf(), label: 'Acceptance template', kind: 'view', definition: definition(), ...attributes },
      },
    });
  }

  test('natural key, name prefix, permissions, quota, bad shape and unknown selector refused, export and apply', async ({
    request,
  }) => {
    const name = nameOf();
    const made = await post(request, { name });
    expect(made.status, show(made)).toBe(201);
    const row = resourceOf(made);
    rows.push(row.id);
    expect(row.attributes).toMatchObject({ name, kind: 'view', sortOrder: 0, active: true });
    expect((await post(request, { name })).status).toBe(409);
    expect((await post(request, { name: 'core.templates.mine' })).status).toBe(400);

    const marker = await post(request, { definition: definition({ collection: { $fill: 'everything' } }) });
    expect(marker.status, show(marker)).toBe(400);
    const shape = await post(request, { definition: { schemaVersion: 1 } });
    expect(shape.status, show(shape)).toBe(400);
    errorAtPointer(shape, '/data/attributes/definition', 'required');
    expect((await post(request, { kind: 'dashboard' })).status).toBe(400);

    if (member !== null) {
      const read = await call(request, member, 'GET', '/api/ui-view-templates');
      expect(read.status, show(read)).toBe(403);
      const write = await call(request, member, 'POST', '/api/ui-view-templates', {
        data: { type: 'ui-view-templates', attributes: { name: nameOf(), label: 'No', kind: 'view', definition: definition() } },
      });
      expect(write.status, show(write)).toBe(403);
    }

    const exported = await call(request, tenantA, 'POST', '/api/admin/config/exports', {
      data: { type: 'config-exports', attributes: {} },
    });
    expect(exported.status, show(exported)).toBe(200);
    const files = attributesOf(exported).files;
    const gone = await call(request, tenantA, 'DELETE', `/api/ui-view-templates/${row.id}`);
    expect(gone.status, show(gone)).toBe(204);
    const planned = await call(request, tenantA, 'POST', '/api/admin/config/plans', {
      data: { type: 'config-plans', attributes: { environment: 'default', mode: 'full', files } },
    });
    expect(planned.status, show(planned)).toBe(200);
    const plan = attributesOf(planned) as { digest: string; steps: { action: string; type: string; key: string }[] };
    expect(plan.steps).toContainEqual(expect.objectContaining({ action: 'create', type: 'ui-view-templates', key: name }));
    const applied = await call(request, tenantA, 'POST', '/api/admin/config/applies', {
      data: {
        type: 'config-applies',
        attributes: {
          environment: 'default',
          mode: 'full',
          files,
          planDigest: plan.digest,
          touchesAdministrators: attributesOf(planned).touchesAdministrators === true,
          allowDestructive: false,
        },
      },
    });
    expect(applied.status, show(applied)).toBe(201);
    const back = await call(request, tenantA, 'GET', `/api/ui-view-templates?filter[name][eq]=${name}`);
    const restored = (back.body.data as { id: string }[])[0];
    expect(restored).toBeDefined();
    rows.push(String(restored?.id));

    // The quota (`quota.ui-view-templates`, default 100) counts every row, the seeded ones too.
    let refused: Awaited<ReturnType<typeof post>> | undefined;
    while (refused === undefined) {
      const next = await post(request);
      if (next.status !== 201) refused = next;
      else rows.push(resourceOf(next).id);
      expect(rows.length, 'the default limit is 100').toBeLessThanOrEqual(120);
    }
    expect(refused.status, show(refused)).toBe(409);
    expect((refused.body.errors as { code: string }[])[0]?.code).toBe('QUOTA_EXCEEDED');
  });
});
