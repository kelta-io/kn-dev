/**
 * Arguments that name a tenant or a user (kn-dev spec p5/21 C21, C24).
 *
 * - A tenant is an id (UUID) or a slug, resolved with `GET /api/admin/tenants?filter[slug][eq]=`
 *   (a platform route: a non-admin gets the server's `403`); none is `TENANT_NOT_FOUND`.
 * - A user is an id or an email, lower-cased and resolved with
 *   `GET /api/users?filter[email][eq]=`; none is `USER_NOT_FOUND`. A user of another tenant
 *   (`--tenant`) is taken by id only, since `/api/users` reads the caller's own tenant.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { callList } from './request.ts';
import { UUID } from './segments.ts';

export interface TenantRef {
  id: string;
  /** The slug when the argument was one. */
  slug: string | null;
}

export async function resolveTenant(ctx: Context, connection: Connection, raw: string): Promise<TenantRef> {
  if (UUID.test(raw)) return { id: raw.toLowerCase(), slug: null };
  if (!/^[a-z0-9][a-z0-9-]{0,62}$/i.test(raw)) {
    throw new CliError('INVALID_ARGUMENTS', `'${raw}' is not a tenant slug or id`);
  }
  const slug = raw.toLowerCase();
  const query = new URLSearchParams({ 'filter[slug][eq]': slug, 'fields[tenants]': 'slug' });
  const list = await callList(ctx, connection, { method: 'GET', path: '/api/admin/tenants', query });
  const found = list.data.find((t) => t.attributes?.slug === slug) ?? list.data[0];
  if (found === undefined) throw new CliError('TENANT_NOT_FOUND', `no tenant has the slug ${slug}`);
  return { id: found.id, slug };
}

export async function resolveUser(
  ctx: Context,
  connection: Connection,
  raw: string,
  otherTenant: boolean,
): Promise<string> {
  if (UUID.test(raw)) return raw.toLowerCase();
  if (otherTenant) {
    throw new CliError(
      'INVALID_ARGUMENTS',
      "with --tenant a user is its id: another tenant's users are not readable here",
    );
  }
  if (!raw.includes('@')) throw new CliError('INVALID_ARGUMENTS', `'${raw}' is not a user id or email`);
  const email = raw.toLowerCase();
  const query = new URLSearchParams({ 'filter[email][eq]': email, 'fields[users]': 'email,status' });
  const list = await callList(ctx, connection, { method: 'GET', path: '/api/users', query });
  const found = list.data.find((u) => String(u.attributes?.email ?? '').toLowerCase() === email) ?? list.data[0];
  if (found === undefined) throw new CliError('USER_NOT_FOUND', `no user has the email ${email}`);
  return found.id;
}
