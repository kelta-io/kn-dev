/** P10.17 R33: configuration changes dispatch the documented event to real flow workers. */
import { expect, test } from '@playwright/test';
import { admin, call, create, dropScratch, isRecord, need, platformAdmin, resourceOf, resourcesOf, scratchCollection, show, uniqueName, until } from '../support/api';
import { setPlatformSetting } from '../support/platform-settings';
import { createFlow, deleteFlow, finishedRun } from '../support/flows';
import { forSlice } from '../support/slices';

test.describe('P10.17 analytics schema events', forSlice('p10/17'), () => {
  test('R33 adding a published column dispatches a value-free event to a flow', async ({ request }) => {
    test.skip(process.env.ANALYTICS_REPLICA_COMPOSE_PROJECT === undefined, 'needs the isolated analytics test stack');
    test.setTimeout(90_000);
    const operator = need(platformAdmin, 'needs a platform admin session to enable analytics');
    const restore = await setPlatformSetting(request, operator, 'analytics.enabled', true);
    const scratch = await scratchCollection(request, admin, [{ name: 'title', type: 'STRING' }, { name: 'size', type: 'INTEGER' }], undefined, uniqueName('an').replace(/_/g, '-'));
    const name = uniqueName('analytics').replace(/[^a-z0-9]/g, '').slice(0, 32);
    let declarationId: string | undefined;
    let flowId: string | undefined;
    try {
      const me = await call(request, admin, 'GET', '/api/me');
      expect(me.status, show(me)).toBe(200);
      const flow = await createFlow(request, admin, {
        trigger: { type: 'event', config: { event: 'analytics-schema.changed' } },
        runAs: resourceOf(me).attributes.email,
      });
      flowId = flow.id;
      const views = (fields: string[]) => [{
        name: 'rows', collection: scratch.name, description: 'Acceptance rows',
        columns: fields.map((field) => ({ field, description: field })),
      }];
      const made = await create(request, admin, '/api/analytics-schemas', 'analytics-schemas', {
        name, displayName: name, version: 1, views: views(['title']), policy: {},
      });
      expect(made.status, show(made)).toBe(201);
      declarationId = resourceOf(made).id;
      const changed = await call(request, admin, 'PATCH', `/api/analytics-schemas/${declarationId}`, {
        data: { type: 'analytics-schemas', id: declarationId, attributes: { views: views(['title', 'size']) } },
      });
      expect(changed.status, show(changed)).toBe(200);
      const found = await until(async () => {
        const listed = await call(request, admin, 'GET', `/api/flow-runs?filter[flow]=${flowId}&page[size]=100`);
        expect(listed.status, show(listed)).toBe(200);
        return resourcesOf(listed).filter((run) => {
          const input = run.attributes.input;
          return isRecord(input) && isRecord(input.details) && input.details.name === name && input.details.kind === 'column_added';
        });
      }, (matches) => matches.length > 0, 60_000);
      expect(found).toHaveLength(1);
      const ended = await finishedRun(request, admin, found[0].id);
      expect(ended.attributes.status).toBe('SUCCEEDED');
      expect(ended.attributes.trigger).toMatchObject({ type: 'event', event: 'analytics-schema.changed' });
      expect(ended.attributes.input).toMatchObject({
        details: { name, version: 1, kind: 'column_added', view: 'rows', column: 'size' },
      });
      const payload = ended.attributes.input as { details: Record<string, unknown> };
      expect(Object.keys(payload.details).sort()).toEqual(['column', 'kind', 'name', 'version', 'view']);
    } finally {
      if (flowId) await deleteFlow(request, admin, flowId);
      if (declarationId) {
        await call(request, admin, 'PATCH', `/api/analytics-schemas/${declarationId}`, {
          data: { type: 'analytics-schemas', id: declarationId, attributes: { status: 'deprecated', sunsetAt: new Date(Date.now() + 90 * 86_400_000).toISOString().slice(0, 10) } },
        });
      }
      await dropScratch(request, admin, scratch);
      await restore();
    }
  });
});
