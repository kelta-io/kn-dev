// Draft helpers for the P8.01 cases (README.md). Nothing here has run.
import { execFileSync } from 'node:child_process';
import { expect, type APIRequestContext } from '@playwright/test';

export const JSON_API = 'application/vnd.api+json';
export const env = (name: string): string => {
  const value = process.env[name];
  if (!value) throw new Error(`${name} is required`);
  return value;
};

export const database = (overrides: Record<string, unknown> = {}) => ({
  host: env('TENANT_PG_HOST'),
  port: 5432,
  database: 'kelta_tenant',
  credential: { username: 'kelta_app', password: env('CREDENTIAL_PASSWORD') },
  ...overrides,
});

export const send = (
  api: APIRequestContext,
  method: 'get' | 'post' | 'patch' | 'delete',
  path: string,
  token: string,
  type?: string,
  attributes?: Record<string, unknown>,
  id?: string,
) =>
  api[method](`${env('API_BASE')}${path}`, {
    headers: { authorization: `Bearer ${token}`, accept: JSON_API, 'content-type': JSON_API },
    data: type ? { data: { type, ...(id ? { id } : {}), attributes } } : undefined,
  });

const admin = (path: string) => `/${env('PLATFORM_SLUG')}/api/admin${path}`;

/** Creates a tenant with a database. A case asserts the answer; `sync` does the rest. */
export const createTenant = (api: APIRequestContext, slug: string, member?: Record<string, unknown>) =>
  send(api, 'post', admin('/tenants'), env('PLATFORM_TOKEN'), 'tenants',
    { slug, name: slug, adminEmail: `admin@${slug}.example.com`, ...(member ? { database: member } : {}) });

export const waitForTenant = async (api: APIRequestContext, id: string, want: string) => {
  await expect
    .poll(
      async () => {
        const row = await send(api, 'get', admin(`/tenants/${id}`), env('PLATFORM_TOKEN'));
        return (await row.json()).data.attributes.status;
      },
      { timeout: 180_000 },
    )
    .toBe(want);
};

export const check = (api: APIRequestContext, overrides: Record<string, unknown> = {}, token = env('PLATFORM_TOKEN')) =>
  send(api, 'post', admin('/tenant-database-checks'), token, 'tenant-database-checks', database(overrides));

export const verdict = async (response: { json(): Promise<any> }) =>
  (await response.json()).data.attributes.verdict as string;

/** Runs SQL on the tenant's server as its owner: what a hostile DBA can do. */
export const asTenantDba = (sql: string) =>
  execFileSync('docker', ['compose', 'exec', '-T', 'tenant-pg', 'psql', '-At', '-U', 'postgres',
    '-d', 'kelta_tenant', '-c', sql], { encoding: 'utf8' }).trim();

export const compose = (...args: string[]) =>
  execFileSync('docker', ['compose', ...args], { encoding: 'utf8' });

export const errorCode = async (response: { json(): Promise<any> }) =>
  (await response.json()).errors?.[0]?.code as string | undefined;
