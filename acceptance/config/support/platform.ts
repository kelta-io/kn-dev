/**
 * The platform admin of the break-glass cases. It signs in through its own tenant, which on the
 * gate is not API_BASE_URL's: PLATFORM_BASE_URL, else API_BASE_URL.
 */
import { admin, type Client } from './api';

const value = (name: string): string => (process.env[name] ?? '').trim().replace(/\/+$/, '');

const token = value('PLATFORM_TOKEN');
export const platformAdmin: Client | null =
  token === '' ? null : { label: 'platform admin', base: value('PLATFORM_BASE_URL') || admin.base, token };

/** The slug of API_BASE_URL's tenant: the last segment of its path. */
export function tenantSlug(): string {
  return new URL(admin.base).pathname.replace(/^\/+|\/+$/g, '').split('/').pop() ?? '';
}
