/**
 * Kn-dev spec ops/ui-portability R7–R10: kn-core refuses, at publish time, a non-setup row that
 * names a runtime component a required renderer cannot draw. No mocked replies.
 *
 * `ui.portability.required-renderers` is platform scope only, so raising it to `[web, apple]`
 * changes every tenant's writes. This describe raises it by trusted SQL on the disposable stack,
 * runs serially and restores the value after; the gate runs it in a pass of its own
 * (`kn-ui-runtime-portability`), never beside the rest of the suite. kn-core reads the setting in
 * each write's own transaction, so the raise needs no reload.
 */
import { sql } from '../support/admin';
import { api, attributes, definition, expect, heading, render, test, validate, type Json } from '../support/runtime';
import { Owned, errorOf, expectFieldError, expectViewDiagnostic, key, makeView, routeRow, segment, update, write } from '../support/routing';

const KEY = 'ui.portability.required-renderers';
// Runtime keys that lack `apple`: kn-shell's own, which wait for their core models (kn-dev spec p8/02 §7,
// PR 2), and the `@kn/blocks` keys kn-apple/catalog/renderer-apple.json does not claim. When apple
// draws `kn.alert`, name another key without it here.
const action = (label: string) => ({ kind: 'component', ref: 'kn.action-button', params: { label, route: 'core.app' } });
const search = { kind: 'component', ref: 'shell.search-results' };
// A view node of a key without `apple`.
const webOnly: Json = { kind: 'component', id: 'web-only', type: 'kn.alert', componentVersion: '1.0.0', props: { title: 'Web only' }, slots: {}, events: {} };
// A view node of a key the watch draws (kn-dev spec p8/02 W5: `kn.stack` claims `watch`).
const stack: Json = { kind: 'component', id: 'stack', type: 'kn.stack', componentVersion: '1.1.0', props: {}, slots: {}, events: {} };
// A setup-bundle block: `surface: authoring` (R6).
const palette: Json = { kind: 'component', id: 'palette', type: 'kn.builder-palette', componentVersion: '1.0.0', props: {}, slots: {}, events: {} };

/** The platform value by SQL: the gate's tenant admin holds no platform grant. */
async function setRequired(value: string[] | null): Promise<void> {
  if (value === null) {
    await sql(`DELETE FROM setting_platform_value WHERE scope = 'platform' AND tier_id IS NULL AND key = :'key'`, { key: KEY });
    return;
  }
  await sql(`INSERT INTO setting_platform_value (id, scope, tier_id, key, value, updated_at)
    VALUES (gen_random_uuid(), 'platform', NULL, :'key', :'value'::jsonb, now())
    ON CONFLICT (scope, tier_id, key) DO UPDATE SET value = EXCLUDED.value, updated_at = now()`, { key: KEY, value: JSON.stringify(value) });
}

async function storedRequired(): Promise<string[] | null> {
  const [value] = await sql(`SELECT value::text FROM setting_platform_value WHERE scope = 'platform' AND tier_id IS NULL AND key = :'key'`, { key: KEY });
  return value === undefined ? null : (JSON.parse(value) as string[]);
}

const diagnosticsOf = (reply: { body: Json }): unknown[] =>
  (Array.isArray(reply.body.errors) ? reply.body.errors : []).map(error => ((error as Json).meta as Json | undefined)?.diagnostic);

test.describe('UI portability', () => {
  test.describe.configure({ mode: 'serial' });
  let owned: Owned;
  let kept: string[] | null = null;

  test.beforeAll(async () => { kept = await storedRequired(); });
  test.beforeEach(({ request }) => { owned = new Owned(request); });
  test.afterEach(async () => { await setRequired(kept); await owned.drop(); });

  test('the required renderers default to web and refuse a tenant value', async ({ request }) => {
    // R7: platform scope only, exposure client, default [web] (the gate stack stores no value).
    const read = await api(request, 'GET', `/api/me/settings/${KEY}`);
    expect(read.status).toBe(200);
    expect(attributes(read.body).value).toEqual(kept ?? ['web']);
    const tenant = await api(request, 'POST', '/api/admin/setting-values',
      { data: { type: 'setting-values', attributes: { key: KEY, scope: 'tenant', value: ['web', 'apple'] } } });
    expect(tenant.status).toBeGreaterThanOrEqual(400);
    expect(tenant.status).toBeLessThan(500);
    expect(attributes((await api(request, 'GET', `/api/me/settings/${KEY}`)).body).value).toEqual(kept ?? ['web']);
  });

  test('a view naming a key without a required renderer answers 422 VIEW_RENDERER_MISSING', async ({ request }) => {
    const stored = await makeView(request, owned);
    await setRequired(['web', 'apple']);
    const reply = await write(request, 'ui-views', { name: key(), displayName: 'Portable', active: true, published: true, definition: definition([webOnly]) });
    expectViewDiagnostic(reply, 'VIEW_RENDERER_MISSING');
    // An edit of a stored view is a publish too.
    const edit = await update(request, 'ui-views', stored.id, { definition: definition([heading('Edited'), webOnly]) });
    expectViewDiagnostic(edit, 'VIEW_RENDERER_MISSING');
  });

  test('a view of keys the apple renderer draws publishes under [web, apple]', async ({ request }) => {
    // Kn-dev spec p8/02 R16: a claimed key passes the publish check.
    await setRequired(['web', 'apple']);
    const reply = await write(request, 'ui-views', { name: key(), displayName: 'Portable', active: true, published: true, definition: definition() });
    expect(reply.status).toBe(201);
    owned.add('ui-views', String((reply.body.data as Json).id));
  });

  test('raising the setting fails no read of a stored view', async ({ request }) => {
    // R10: the check runs at publish; a stored view keeps rendering.
    const view = await makeView(request, owned);
    await setRequired(['web', 'apple']);
    const reply = await render(request, view.name);
    expect(reply.status).toBe(200);
  });

  test('ui-view-validations reports VIEW_RENDERER_MISSING without writing', async ({ request }) => {
    await setRequired(['web', 'apple']);
    const result = await validate(request, definition([webOnly]));
    expect(result.status).toBe(201);
    expect(attributes(result.body).valid).toBe(false);
    expect(attributes(result.body).diagnostics).toEqual(expect.arrayContaining([
      expect.objectContaining({ code: 'VIEW_RENDERER_MISSING', pointer: '/nodes/0' }),
    ]));
  });

  test('a watch view naming a key without watch answers 422 VIEW_RENDERER_MISSING', async ({ request }) => {
    // Kn-dev spec p8/02 W3: a watch view is checked against `watch`, whatever the required set;
    // `kn.page-header` is drawn by web and apple only.
    const reply = await write(request, 'ui-views', { name: key(), displayName: 'Wrist', active: true, published: true, formFactor: 'watch', definition: definition() });
    expectViewDiagnostic(reply, 'VIEW_RENDERER_MISSING');
    expect(errorOf(reply, 'VIEW_INVALID')).toMatchObject({ detail: expect.stringContaining('watch') });
    // The same definition as a standard view publishes; the validation reports what a write would.
    await makeView(request, owned, definition());
    const result = await api(request, 'POST', '/api/ui-view-validations',
      { data: { type: 'view-validations', attributes: { definition: definition(), published: true, formFactor: 'watch' } } });
    expect(result.status).toBe(201);
    expect(attributes(result.body).valid).toBe(false);
    expect(attributes(result.body).diagnostics).toEqual(expect.arrayContaining([
      expect.objectContaining({ code: 'VIEW_RENDERER_MISSING', pointer: '/nodes/0', message: expect.stringContaining('watch') }),
    ]));
  });

  test('a watch view of keys the watch draws publishes and is listed in watchViews', async ({ request }) => {
    // Kn-dev spec p8/02 W3: passes once `kn.stack` claims `watch` (W5).
    const name = key();
    const reply = await write(request, 'ui-views', { name, displayName: 'Wrist', active: true, published: true, formFactor: 'watch', definition: definition([stack]) });
    expect(reply.status).toBe(201);
    owned.add('ui-views', String((reply.body.data as Json).id));
    const manifest = await api(request, 'GET', '/api/ui/manifest');
    expect(manifest.status).toBe(200);
    expect(attributes(manifest.body).watchViews).toEqual(expect.arrayContaining([{ name, title: 'Wrist' }]));
  });

  test('a setup view is exempt', async ({ request }) => {
    // R8: setup rows run on web setup only.
    await setRequired(['web', 'apple']);
    await makeView(request, owned, definition(), { area: 'setup' });
  });

  test('an authoring key in an app view gets only VIEW_SETUP_CODE', async ({ request }) => {
    // R9: the setup-code refusal comes first and alone, whatever the required set.
    await setRequired(['web', 'apple']);
    const reply = await write(request, 'ui-views', { name: key(), displayName: 'Authoring', active: true, published: true, definition: definition([palette]) });
    expectViewDiagnostic(reply, 'VIEW_SETUP_CODE');
    expect(diagnosticsOf(reply)).not.toContain('VIEW_RENDERER_MISSING');
  });

  test('a route naming a key without a required renderer answers 400 routeRendererMissing', async ({ request }) => {
    await setRequired(['web', 'apple']);
    expectFieldError(await write(request, 'ui-routes', routeRow(`/${segment()}`, search)), 'routeRendererMissing', 'target');
    // An authoring target stays routeSetupCode (R9).
    const code = await write(request, 'ui-routes', routeRow(`/${segment()}`, { kind: 'component', ref: 'kn.setup-directory' }));
    expectFieldError(code, 'routeSetupCode', 'target');
    expect(errorOf(code, 'routeRendererMissing')).toBeUndefined();
  });

  test('a slot naming a key without a required renderer answers 400 slotRendererMissing', async ({ request }) => {
    await setRequired(['web', 'apple']);
    // The renderer is checked before the placement, so a view-only key without `apple` shows it.
    const webOnlySlot = { kind: 'component', ref: 'kn.alert', params: { title: 'Web only' } };
    const reply = await write(request, 'ui-slot-assignments', { name: key(), active: true, slot: 'shell.overlay', target: webOnlySlot });
    expectFieldError(reply, 'slotRendererMissing', 'target');
    // A slot key apple draws is placed under [web, apple].
    const placed = await write(request, 'ui-slot-assignments', { name: key(), active: true, slot: 'shell.overlay', target: action('Go') });
    expect(placed.status).toBe(201);
    owned.add('ui-slot-assignments', String((placed.body.data as Json).id));
  });
});
