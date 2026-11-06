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

export function reset(request: APIRequestContext, attrs: Json, token?: string, base?: string) {
  return api(request, 'POST', '/api/admin/config/item-resets', { data: { type: 'config-item-resets', attributes: attrs } }, { token, base });
}

/** Every case ends here, so a failed case cannot leave the next one on a broken admin. */
export async function resetAdminUi(request: APIRequestContext): Promise<void> {
  expect((await reset(request, { scope: 'admin-ui' })).status).toBe(201);
}

export async function rows(request: APIRequestContext, type: string): Promise<Json[]> {
  const reply = await api(request, 'GET', `/api/${type}?page[size]=500`);
  expect(reply.status).toBe(200);
  return reply.body.data as Json[];
}

export async function row(request: APIRequestContext, type: string, key: string, field = 'name'): Promise<Json> {
  const match = (await rows(request, type)).find((item) => (item.attributes as Json)[field] === key);
  expect(match, `${type} ${key}`).toBeTruthy();
  return match as Json;
}

export async function patch(request: APIRequestContext, type: string, item: Json, attrs: Json, token?: string) {
  const current = await api(request, 'GET', `/api/${type}/${String(item.id)}`, undefined, { token });
  expect(current.status).toBe(200);
  return api(request, 'PATCH', `/api/${type}/${String(item.id)}`, { data: { type, id: item.id, attributes: attrs } },
    { token, headers: { 'If-Match': current.headers.etag } });
}

export async function manifest(request: APIRequestContext, token?: string): Promise<Json> {
  const reply = await api(request, 'GET', '/api/ui/manifest', undefined, { token });
  expect(reply.status).toBe(200);
  return attributes(reply.body);
}

export async function catalog(request: APIRequestContext, token?: string): Promise<Record<string, unknown>> {
  const reply = await api(request, 'GET', '/api/ui/messages', undefined, { token });
  expect(reply.status).toBe(200);
  expect(resource(reply.body).type).toBe('ui-message-catalogs');
  return attributes(reply.body).messages as Record<string, unknown>;
}

/** Setup routes keep their Phase 1 paths: the hub is `/setup`, the rest sit at the tenant's root. */
export function adminPath(route = '/setup'): string { return `/${required('UI_TENANT_SLUG')}${route}`; }
