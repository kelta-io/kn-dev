/** P2/41 fixtures: admin rows through the API, and trusted SQL on the disposable stack only. */
import { execFile } from 'node:child_process';
import type { APIRequestContext } from '@playwright/test';
import { api, attributes, expect, required, resource, type Json } from './runtime';

const PSQL = ['-X', '-q', '-A', '-t', '-v', 'ON_ERROR_STOP=1'];

/** Runs on the stack's PG* environment, as acceptance/authz does. Never a production path. */
export async function sql(statement: string, variables: Record<string, string> = {}): Promise<string[]> {
  const bind = Object.entries({ slug: required('UI_TENANT_SLUG'), ...variables }).flatMap(([key, value]) => ['-v', `${key}=${value}`]);
  return new Promise((resolve, reject) => {
    const child = execFile('psql', [...PSQL, ...bind], { timeout: 10_000, maxBuffer: 1024 * 1024 }, (error, stdout) => {
      if (error) reject(error);
      else resolve(stdout.trim().split('\n').filter(Boolean));
    });
    child.stdin?.end(`${statement}\n`);
  });
}

/** Rewrites a seeded view's first page header title with no event, no version and no history. */
export async function retitleBySql(view: string, title: string): Promise<void> {
  await sql(`UPDATE ui_view SET definition = jsonb_set(definition, '{nodes,0,props,title}', to_jsonb(:'title'::text)), updated_at = now()
    WHERE name = :'view' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`, { view, title });
}

/**
 * Breaks a seeded view's stored definition by SQL and returns its repair. The case's own reset is
 * the repair it tests; this one runs in its `finally` for when no reset got through (gate pair
 * 45286621949, split: every reset answered `503` while the edge was closed, and `core.setup` stayed
 * broken for every later suite on the tenant). It writes the kept definition back only while the
 * row is still the broken one, so after a reset that worked it changes nothing.
 */
export async function breakViewBySql(view: string): Promise<() => Promise<void>> {
  const where = `name = :'view' AND tenant_id = (SELECT id FROM tenant WHERE slug = :'slug')`;
  const [definition] = await sql(`SELECT definition::text FROM ui_view WHERE ${where}`, { view });
  expect(definition, `the view ${view}`).toBeTruthy();
  await sql(`UPDATE ui_view SET definition = '{"broken":true}', updated_at = now() WHERE ${where}`, { view });
  return async () => {
    await sql(`UPDATE ui_view SET definition = :'definition'::jsonb, updated_at = now()
      WHERE ${where} AND definition = '{"broken":true}'::jsonb`, { view, definition: definition! });
  };
}

/** A reset that recreates every setup row writes each one through the pipeline: allow it a minute. */
export function reset(request: APIRequestContext, attrs: Json, token?: string, base?: string) {
  return api(request, 'POST', '/api/admin/config/item-resets', { data: { type: 'config-item-resets', attributes: attrs } }, { token, base, timeout: 60_000 });
}

/**
 * Every case ends here, so a failed case cannot leave the next one on a broken admin. A `503` is
 * kn-core's busy refusal while the tenant's authorization converges after the case's change; the
 * refused reset wrote nothing, so it is sent again for up to 15 s from the refusal.
 */
export async function resetAdminUi(request: APIRequestContext): Promise<void> {
  let reply = await reset(request, { scope: 'admin-ui' });
  const deadline = Date.now() + 15_000;
  while (reply.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    reply = await reset(request, { scope: 'admin-ui' });
  }
  expect(reply.status).toBe(201);
}

export async function rows(request: APIRequestContext, type: string): Promise<Json[]> {
  const reply = await api(request, 'GET', `/api/${type}?page[size]=500`);
  expect(reply.status).toBe(200);
  return reply.body.data as Json[];
}

/** One row by a unique field, filtered on the server (a type may hold more rows than one page). */
export async function row(request: APIRequestContext, type: string, key: string, field = 'name'): Promise<Json> {
  const reply = await api(request, 'GET', `/api/${type}?filter[${field}][eq]=${encodeURIComponent(key)}`);
  expect(reply.status).toBe(200);
  const match = (reply.body.data as Json[]).find((item) => (item.attributes as Json)[field] === key);
  expect(match, `${type} ${key}`).toBeTruthy();
  return match as Json;
}

export async function patch(request: APIRequestContext, type: string, item: Json, attrs: Json, token?: string) {
  const current = await api(request, 'GET', `/api/${type}/${String(item.id)}`, undefined, { token });
  expect(current.status).toBe(200);
  return api(request, 'PATCH', `/api/${type}/${String(item.id)}`, { data: { type, id: item.id, attributes: attrs } },
    { token, headers: { 'If-Match': current.headers.etag } });
}

/**
 * The manifest's attributes, with its included `routes` and `menus` attributes beside them. A `503`
 * is kn-core's busy refusal while a replica's authorization converges after the previous case's
 * reset (gate 43023081834: "view admission: authorization is converging"), so it is read again for
 * up to 15 s, as `support/config.ts` reads it: no case here expects the manifest to refuse.
 */
export async function manifest(request: APIRequestContext, token?: string): Promise<Json> {
  const deadline = Date.now() + 15_000;
  let reply = await api(request, 'GET', '/api/ui/manifest', undefined, { token });
  while (reply.status === 503 && Date.now() < deadline) {
    await new Promise((resolve) => setTimeout(resolve, 250));
    reply = await api(request, 'GET', '/api/ui/manifest', undefined, { token });
  }
  expect(reply.status).toBe(200);
  const included = (type: string) => ((reply.body.included ?? []) as Json[]).filter((item) => item.type === type).map((item) => item.attributes as Json);
  return { ...attributes(reply.body), routes: included('ui-routes'), menus: included('ui-menus') };
}

export async function catalog(request: APIRequestContext, token?: string): Promise<Record<string, unknown>> {
  const reply = await api(request, 'GET', '/api/ui/messages', undefined, { token });
  expect(reply.status).toBe(200);
  expect(resource(reply.body).type).toBe('ui-message-catalogs');
  return attributes(reply.body).messages as Record<string, unknown>;
}

/** Setup routes keep their Phase 1 paths: the hub is `/setup`, the rest sit at the tenant's root. */
export function adminPath(route = '/setup'): string { return `/${required('UI_TENANT_SLUG')}${route}`; }
