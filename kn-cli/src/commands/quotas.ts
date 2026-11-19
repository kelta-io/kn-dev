/**
 * `kelta quotas list|set|clear` (kn-dev spec p5/21 C29, C30): quotas are settings (spec p2/06 C1,
 * C7). A tenant reads its own; only a platform admin sets or clears one, per tenant (`--tenant`),
 * through the target tenant's setting values. The command is not a general settings writer: a key
 * outside the `quota` category is `NOT_A_QUOTA`.
 */
import type { Connection } from '../auth/session.ts';
import { type CommandDefinition, type Context, confirm, stringOption } from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { CliError } from '../errors.ts';
import { attribute, type Column, LIST_OPTIONS, runList } from './shared/lists.ts';
import { resolveTenant } from './shared/refs.ts';
import { call, callList, callOne } from './shared/request.ts';
import { segment } from './shared/segments.ts';

const TENANT_REQUIRED = { flags: '--tenant <tenant>', description: 'the tenant (slug or id; platform admin)' };

const COLUMNS: Column[] = [
  attribute('key'),
  { header: 'limit', value: (r) => (r.attributes?.value === null ? 'none' : r.attributes?.value) },
  { header: 'source', value: (r) => (r.attributes?.source as { scope?: unknown } | undefined)?.scope },
  { header: 'usage', value: (r) => r.meta?.usage },
];

export const listQuotas: CommandDefinition = {
  group: 'quotas',
  name: 'list',
  summary: "Show the tenant's quotas: limit, where it comes from, and usage",
  arguments: [],
  options: [
    { flags: '--tenant <tenant>', description: "another tenant's quotas (slug or id; platform admin)" },
    ...LIST_OPTIONS,
  ],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta quotas list', description: "the tenant's quotas and their use" }],
  async run(ctx, _args, options) {
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const tenant = stringOption(options, 'tenant');
    const query = new URLSearchParams({ 'filter[category][eq]': 'quota' });
    const path =
      tenant === undefined
        ? '/api/admin/settings'
        : `/api/admin/tenants/${segment((await resolveTenant(ctx, connection, tenant)).id, 'tenant id')}/settings`;
    return runList(ctx, connection, path, query, options, COLUMNS);
  },
};

function tenantOf(options: Readonly<Record<string, unknown>>): string {
  const tenant = stringOption(options, 'tenant');
  if (tenant === undefined) {
    throw new CliError('INVALID_ARGUMENTS', '--tenant is required: a tenant cannot change its own quotas');
  }
  return tenant;
}

/** `<limit>`: an integer of at least 0, or `none` for no limit. */
export function limitOf(raw: string): number | null {
  if (raw === 'none') return null;
  if (!/^(0|[1-9]\d*)$/.test(raw) || !Number.isSafeInteger(Number(raw))) {
    throw new CliError('INVALID_ARGUMENTS', `a limit is a whole number of at least 0, or none: '${raw}'`);
  }
  return Number(raw);
}

/** The tenant's path, after checking the key is a quota (C30). */
async function quotaPath(ctx: Context, connection: Connection, tenant: string, key: string): Promise<string> {
  const k = segment(key, 'setting key');
  const base = `/api/admin/tenants/${segment((await resolveTenant(ctx, connection, tenant)).id, 'tenant id')}`;
  const setting = await callOne(ctx, connection, { method: 'GET', path: `${base}/settings/${k}` });
  const definition = setting.data.attributes?.definition as { category?: unknown } | undefined;
  if (definition?.category !== 'quota') {
    throw new CliError('NOT_A_QUOTA', `${key} is not a quota; quotas list shows the quota keys`);
  }
  return base;
}

async function tenantValueId(ctx: Context, connection: Connection, base: string, key: string): Promise<string | null> {
  const list = await callList(ctx, connection, {
    method: 'GET',
    path: `${base}/setting-values`,
    query: new URLSearchParams({ 'filter[key]': key }),
  });
  const found = list.data.find((v) => v.attributes?.key === key && (v.attributes?.scope ?? 'tenant') === 'tenant');
  return found?.id ?? null;
}

export const setQuota: CommandDefinition = {
  group: 'quotas',
  name: 'set',
  summary: "Set a tenant's quota (platform admin)",
  arguments: [
    { name: 'key', description: 'the quota key (quotas list)', required: true },
    { name: 'limit', description: 'a whole number, or none for no limit', required: true },
  ],
  options: [TENANT_REQUIRED, { flags: '--yes', description: 'do not ask first' }],
  dangerous: true,
  requiresSession: true,
  examples: [
    {
      command: 'kelta quotas set <key> <limit> --tenant <tenant> --yes',
      description: "set a tenant's quota (platform admin)",
    },
  ],
  async run(ctx, args, options) {
    const [key, raw] = args as [string, string];
    const tenant = tenantOf(options);
    segment(key, 'setting key');
    const value = limitOf(raw);
    await confirm(ctx, options.yes === true, `Set ${key} to ${raw} for ${tenant}?`);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const base = await quotaPath(ctx, connection, tenant, key);
    const id = await tenantValueId(ctx, connection, base, key);
    const doc =
      id === null
        ? await callOne(ctx, connection, {
            method: 'POST',
            path: `${base}/setting-values`,
            body: { data: { type: 'setting-values', attributes: { key, scope: 'tenant', value } } },
          })
        : await callOne(ctx, connection, {
            method: 'PATCH',
            path: `${base}/setting-values/${segment(id, 'value id')}`,
            body: { data: { type: 'setting-values', id, attributes: { value } } },
          });
    return { data: doc, text: `set ${key} to ${raw} for ${tenant}` };
  },
};

export const clearQuota: CommandDefinition = {
  group: 'quotas',
  name: 'clear',
  summary: "Clear a tenant's own quota value, so its tier's or the platform's applies (platform admin)",
  arguments: [{ name: 'key', description: 'the quota key', required: true }],
  options: [TENANT_REQUIRED, { flags: '--yes', description: 'do not ask first' }],
  dangerous: true,
  requiresSession: true,
  examples: [{ command: 'kelta quotas clear <key> --tenant <tenant> --yes', description: 'back to the default' }],
  async run(ctx, args, options) {
    const key = args[0] as string;
    const tenant = tenantOf(options);
    segment(key, 'setting key');
    await confirm(ctx, options.yes === true, `Clear ${key} for ${tenant}?`);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const base = await quotaPath(ctx, connection, tenant, key);
    const id = await tenantValueId(ctx, connection, base, key);
    if (id === null)
      return { data: { meta: { cleared: false } }, text: `${tenant} has no value of its own for ${key}` };
    await call(ctx, connection, { method: 'DELETE', path: `${base}/setting-values/${segment(id, 'value id')}` });
    return { data: { meta: { cleared: true } }, text: `cleared ${key} for ${tenant}` };
  },
};

export const QUOTA_COMMANDS: readonly CommandDefinition[] = [listQuotas, setQuota, clearQuota];
