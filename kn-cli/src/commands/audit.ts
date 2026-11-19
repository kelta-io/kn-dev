/**
 * `kelta audit events|config|platform` (kn-dev spec p5/21 C32): the tenant's audit log
 * (`/api/audit-events`, spec p2/11), the configuration history (`/api/admin/config/audit`, spec
 * p2/22, keyset pages through `links.next`) and the platform's log (`/api/admin/audit-events`, a
 * platform command). `--since` and `--until` take RFC 3339 instants.
 */
import { type CommandDefinition, stringOption } from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { instant } from './shared/input.ts';
import { attribute, ID, LIST_OPTIONS, runList } from './shared/lists.ts';
import { resolveTenant, resolveUser } from './shared/refs.ts';

const TIME_OPTIONS = [
  { flags: '--since <instant>', description: 'only entries at or after this instant (RFC 3339)' },
  { flags: '--until <instant>', description: 'only entries before this instant (RFC 3339)' },
] as const;

function times(options: Readonly<Record<string, unknown>>): { since?: string; until?: string } {
  const since = stringOption(options, 'since');
  const until = stringOption(options, 'until');
  return {
    ...(since === undefined ? {} : { since: instant(since, '--since') }),
    ...(until === undefined ? {} : { until: instant(until, '--until') }),
  };
}

const EVENT_COLUMNS = [
  attribute('occurredAt'),
  attribute('category'),
  attribute('eventType'),
  attribute('outcome'),
  ID,
];

export const auditEvents: CommandDefinition = {
  group: 'audit',
  name: 'events',
  summary: "The tenant's audit log, newest first",
  arguments: [],
  options: [
    { flags: '--category <category>', description: 'only this category (sign-in, …)' },
    { flags: '--type <eventType>', description: 'only this event type' },
    { flags: '--user <user>', description: "only this user's events (id or email)" },
    ...TIME_OPTIONS,
    ...LIST_OPTIONS,
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    {
      command: 'kelta audit events --category <category> --since 2026-11-01T00:00:00Z',
      description: 'audit events since a date',
    },
  ],
  async run(ctx, _args, options) {
    const { since, until } = times(options);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const query = new URLSearchParams({ sort: '-occurredAt' });
    const category = stringOption(options, 'category');
    if (category !== undefined) query.set('filter[category][eq]', category);
    const type = stringOption(options, 'type');
    if (type !== undefined) query.set('filter[eventType][eq]', type);
    const user = stringOption(options, 'user');
    if (user !== undefined) query.set('filter[user][eq]', await resolveUser(ctx, connection, user, false));
    if (since !== undefined) query.set('filter[occurredAt][gte]', since);
    if (until !== undefined) query.set('filter[occurredAt][lt]', until);
    return runList(ctx, connection, '/api/audit-events', query, options, EVENT_COLUMNS);
  },
};

export const auditConfig: CommandDefinition = {
  group: 'audit',
  name: 'config',
  summary: 'Configuration changes, newest first',
  arguments: [],
  options: [{ flags: '--type <configType>', description: 'only this config type' }, ...TIME_OPTIONS, ...LIST_OPTIONS],
  dangerous: false,
  requiresSession: true,
  examples: [
    {
      command: 'kelta audit config --type <config-type> --max 50',
      description: 'the latest changes of one config type',
    },
  ],
  async run(ctx, _args, options) {
    const { since, until } = times(options);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const query = new URLSearchParams();
    const type = stringOption(options, 'type');
    if (type !== undefined) query.set('filter[configType][eq]', type);
    if (since !== undefined) query.set('filter[since]', since);
    if (until !== undefined) query.set('filter[until]', until);
    return runList(ctx, connection, '/api/admin/config/audit', query, options, [
      attribute('changedAt'),
      attribute('configType'),
      attribute('operation'),
      attribute('recordId'),
      ID,
    ]);
  },
};

export const auditPlatform: CommandDefinition = {
  group: 'audit',
  name: 'platform',
  summary: "The platform's audit log, newest first (platform admin)",
  arguments: [],
  options: [
    { flags: '--type <eventType>', description: 'only this event type' },
    { flags: '--tenant <tenant>', description: 'only events about this tenant (slug or id)' },
    ...TIME_OPTIONS,
    ...LIST_OPTIONS,
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    { command: 'kelta audit platform --tenant <tenant>', description: 'platform audit events about one tenant' },
  ],
  async run(ctx, _args, options) {
    const { since, until } = times(options);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const query = new URLSearchParams({ sort: '-occurredAt' });
    const type = stringOption(options, 'type');
    if (type !== undefined) query.set('filter[eventType][eq]', type);
    const tenant = stringOption(options, 'tenant');
    if (tenant !== undefined)
      query.set('filter[targetTenantId][eq]', (await resolveTenant(ctx, connection, tenant)).id);
    if (since !== undefined) query.set('filter[occurredAt][gte]', since);
    if (until !== undefined) query.set('filter[occurredAt][lt]', until);
    return runList(ctx, connection, '/api/admin/audit-events', query, options, [
      attribute('occurredAt'),
      attribute('eventType'),
      attribute('targetTenantId'),
      ID,
    ]);
  },
};

export const AUDIT_COMMANDS: readonly CommandDefinition[] = [auditEvents, auditConfig, auditPlatform];
