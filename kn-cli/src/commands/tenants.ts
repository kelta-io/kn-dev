/**
 * `kelta tenants list|get|create|update` (kn-dev spec p5/21 C31): platform commands on
 * `/api/admin/tenants` (spec p1/06), reached on the caller's own tenant's base URL. `--tier` is the
 * tenant's `edition`. `create --claim-link-out` mints the first admin's claim link into a new
 * `0600` file, so the operator hands over the first sign-in.
 */
import { type CommandDefinition, confirm, describeOutput, stringOption } from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { CliError, describeFailure, renderFailure } from '../errors.ts';
import { attribute, ID, LIST_OPTIONS, runList } from './shared/lists.ts';
import { resolveTenant } from './shared/refs.ts';
import { callOne, type Resource } from './shared/request.ts';
import { segment } from './shared/segments.ts';
import { requireSession } from './shared/session.ts';
import { mintClaimLink } from './users/index.ts';

function tenantText(tenant: Resource): string {
  const a = tenant.attributes ?? {};
  return [
    `id\t${tenant.id}`,
    ...Object.entries(a).map(([k, v]) => `${k}\t${typeof v === 'string' ? v : JSON.stringify(v)}`),
  ].join('\n');
}

export const listTenants: CommandDefinition = {
  group: 'tenants',
  name: 'list',
  summary: 'List tenants (platform admin)',
  arguments: [],
  options: [{ flags: '--status <status>', description: 'only tenants in this status' }, ...LIST_OPTIONS],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta tenants list --status ACTIVE', description: 'the active tenants' }],
  async run(ctx, _args, options) {
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const query = new URLSearchParams();
    const status = stringOption(options, 'status');
    if (status !== undefined) query.set('filter[status][eq]', status);
    return runList(ctx, connection, '/api/admin/tenants', query, options, [
      ID,
      attribute('slug'),
      attribute('name'),
      attribute('status'),
      attribute('edition'),
    ]);
  },
};

export const getTenant: CommandDefinition = {
  group: 'tenants',
  name: 'get',
  summary: 'Show one tenant (platform admin)',
  arguments: [{ name: 'tenant', description: 'slug or id', required: true }],
  options: [],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta tenants get <tenant>', description: 'one tenant by slug or id' }],
  async run(ctx, args) {
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const { id } = await resolveTenant(ctx, connection, args[0] as string);
    const doc = await callOne(ctx, connection, {
      method: 'GET',
      path: `/api/admin/tenants/${segment(id, 'tenant id')}`,
    });
    return { data: doc, text: tenantText(doc.data) };
  },
};

export const createTenant: CommandDefinition = {
  group: 'tenants',
  name: 'create',
  summary: 'Create a tenant and its first admin (platform admin)',
  arguments: [],
  options: [
    { flags: '--slug <slug>', description: "the tenant's slug (required)" },
    { flags: '--name <name>', description: "the tenant's name (required)" },
    { flags: '--tier <code>', description: "the tenant's tier (edition); default the platform's" },
    { flags: '--admin-email <email>', description: "the first admin's email (required)" },
    { flags: '--admin-first-name <name>', description: "the first admin's first name" },
    { flags: '--admin-last-name <name>', description: "the first admin's last name" },
    { flags: '--claim-link-out <path>', description: "write the first admin's claim link to this new 0600 file" },
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    {
      command: 'kelta tenants create --slug <slug> --name <name> --admin-email <email> --claim-link-out <file>',
      description: "create a tenant and write its first admin's claim link",
    },
  ],
  async run(ctx, _args, options) {
    const required = (name: string, flag: string): string => {
      const value = stringOption(options, name);
      if (value === undefined || value.trim() === '') throw new CliError('INVALID_ARGUMENTS', `${flag} is required`);
      return value;
    };
    const attributes: Record<string, unknown> = {
      slug: required('slug', '--slug'),
      name: required('name', '--name'),
      adminEmail: required('adminEmail', '--admin-email'),
    };
    for (const [option, name] of [
      ['tier', 'edition'],
      ['adminFirstName', 'adminFirstName'],
      ['adminLastName', 'adminLastName'],
    ] as const) {
      const value = stringOption(options, option);
      if (value !== undefined) attributes[name] = value;
    }
    const out = stringOption(options, 'claimLinkOut');
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    if (out !== undefined) await requireSession(connection);
    const doc = await callOne(ctx, connection, {
      method: 'POST',
      path: '/api/admin/tenants',
      body: { data: { type: 'tenants', attributes } },
    });
    const adminUserId = typeof doc.meta?.adminUserId === 'string' ? doc.meta.adminUserId : null;
    const text = `created tenant ${String(attributes.slug)} ${doc.data.id}; first admin ${adminUserId ?? '-'}`;
    if (out === undefined) return { data: doc, text };
    try {
      if (adminUserId === null)
        throw new CliError('INVALID_RESPONSE', 'the answer names no first admin (meta.adminUserId)');
      const link = await mintClaimLink(ctx, { connection, userId: adminUserId, tenantId: doc.data.id }, out);
      return { data: doc, text: `${text}\n${link.text ?? ''}` };
    } catch (error) {
      const { errors } = describeFailure(error);
      const rerun = `kelta users claim-link ${adminUserId ?? '<admin id>'} --tenant ${String(attributes.slug)} --out <path>`;
      ctx.rt.io.err(
        `the tenant ${String(attributes.slug)} was created, but its admin's claim link was not: run ${rerun}\n`,
      );
      ctx.rt.io.err(renderFailure(errors, describeOutput(ctx)));
      return { data: doc, text, exitCode: 1 };
    }
  },
};

export const updateTenant: CommandDefinition = {
  group: 'tenants',
  name: 'update',
  summary: "Change a tenant's name, tier or status (platform admin)",
  arguments: [{ name: 'tenant', description: 'slug or id', required: true }],
  options: [
    { flags: '--name <name>', description: 'the new name' },
    { flags: '--tier <code>', description: 'the new tier (edition)' },
    { flags: '--status <status>', description: 'the new status' },
    { flags: '--yes', description: 'do not ask before a status change' },
  ],
  dangerous: true,
  requiresSession: true,
  examples: [
    { command: 'kelta tenants update <tenant> --name <name>', description: 'rename a tenant' },
    { command: 'kelta tenants update <tenant> --status SUSPENDED --yes', description: 'suspend a tenant' },
  ],
  asks: (_args, options) => options.status !== undefined,
  async run(ctx, args, options) {
    const attributes: Record<string, unknown> = {};
    for (const [option, name] of [
      ['name', 'name'],
      ['tier', 'edition'],
      ['status', 'status'],
    ] as const) {
      const value = stringOption(options, option);
      if (value !== undefined) attributes[name] = value;
    }
    if (Object.keys(attributes).length === 0)
      throw new CliError('INVALID_ARGUMENTS', 'pass --name, --tier or --status');
    if (attributes.status !== undefined) {
      await confirm(ctx, options.yes === true, `Set ${args[0]}'s status to ${String(attributes.status)}?`);
    }
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const { id } = await resolveTenant(ctx, connection, args[0] as string);
    const doc = await callOne(ctx, connection, {
      method: 'PATCH',
      path: `/api/admin/tenants/${segment(id, 'tenant id')}`,
      body: { data: { type: 'tenants', id, attributes } },
    });
    return { data: doc, text: `updated tenant ${doc.data.id}` };
  },
};

export const TENANT_COMMANDS: readonly CommandDefinition[] = [listTenants, getTenant, createTenant, updateTenant];
