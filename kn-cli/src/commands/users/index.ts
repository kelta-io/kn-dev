/**
 * `kelta users invite|reset-password|claim-link|sign-ins` (kn-dev spec p5/21 C20–C25). Listing and
 * changing users is `kelta records … users` (C20). Invite, reset and claim link are kn-identity's
 * routes on the issuer (C3) and need a session (C4); `--tenant` names another tenant's user, for a
 * platform admin (C24).
 */
import type { Connection } from '../../auth/session.ts';
import { type CommandDefinition, type Context, confirm, type Result, stringOption } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { CliError } from '../../errors.ts';
import { type IssuerRoute, postIssuer } from '../../http/issuer.ts';
import { writeNewPrivateFile } from '../shared/files.ts';
import { attribute, ID, LIST_OPTIONS, runList } from '../shared/lists.ts';
import { resolveTenant, resolveUser } from '../shared/refs.ts';
import type { ResourceDocument } from '../shared/request.ts';
import { segment } from '../shared/segments.ts';
import { requireSession } from '../shared/session.ts';

const USER_ARGUMENT = { name: 'user', description: 'a user id, or an email of this tenant', required: true };
const TENANT_OPTION = { flags: '--tenant <tenant>', description: "another tenant's user (platform admin): slug or id" };

interface Target {
  connection: Connection;
  userId: string;
  tenantId: string | null;
}

/** The connection, the session check (C4) and the user and tenant of an issuer command. */
async function target(ctx: Context, raw: string, options: Readonly<Record<string, unknown>>): Promise<Target> {
  const tenantRaw = stringOption(options, 'tenant');
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  await requireSession(connection);
  const tenantId = tenantRaw === undefined ? null : (await resolveTenant(ctx, connection, tenantRaw)).id;
  const userId = await resolveUser(ctx, connection, raw, tenantId !== null);
  return { connection, userId, tenantId };
}

function body(type: string, t: Target): unknown {
  return { data: { type, attributes: { userId: t.userId, ...(t.tenantId === null ? {} : { tenantId: t.tenantId }) } } };
}

async function delivery(ctx: Context, route: IssuerRoute, t: Target, what: string): Promise<Result> {
  const doc = (await postIssuer(ctx.rt, t.connection, ctx.verbose, route, body(route, t))) as ResourceDocument;
  const id = typeof doc?.data?.id === 'string' ? doc.data.id : '-';
  const expires = String(doc?.data?.attributes?.expiresAt ?? '-');
  return {
    data: doc,
    text: `${what} queued for ${t.userId}: operation ${id}, link valid until ${expires}. The mail is queued, not yet delivered.`,
  };
}

export const invite: CommandDefinition = {
  group: 'users',
  name: 'invite',
  summary: "Send (or resend) a user's invitation",
  arguments: [USER_ARGUMENT],
  options: [TENANT_OPTION],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta users invite <email>', description: 'send a user an invitation' }],
  async run(ctx, args, options) {
    return delivery(ctx, 'user-invitations', await target(ctx, args[0] as string, options), 'invitation');
  },
};

export const resetPassword: CommandDefinition = {
  group: 'users',
  name: 'reset-password',
  summary: "Send a password reset; it ends the user's sessions and forces a change",
  arguments: [USER_ARGUMENT],
  options: [TENANT_OPTION, { flags: '--yes', description: 'do not ask first' }],
  dangerous: true,
  requiresSession: true,
  examples: [
    {
      command: 'kelta users reset-password <email> --yes',
      description: "send a password reset and end the user's sessions",
    },
  ],
  async run(ctx, args, options) {
    await confirm(ctx, options.yes === true, `Reset the password of ${args[0]} and end their sessions?`);
    return delivery(ctx, 'admin-password-resets', await target(ctx, args[0] as string, options), 'password reset');
  },
};

/** Mints a claim link and prints it once, or writes it to `out` (C23). */
export async function mintClaimLink(ctx: Context, t: Target, out: string | undefined): Promise<Result> {
  const doc = (await postIssuer(
    ctx.rt,
    t.connection,
    ctx.verbose,
    'claim-links',
    body('claim-links', t),
  )) as ResourceDocument;
  const url = doc?.data?.attributes?.url;
  if (typeof url !== 'string' || url === '') throw new CliError('INVALID_RESPONSE', 'the claim link answer has no url');
  if (out === undefined) return { data: doc, text: url };
  writeNewPrivateFile(out, `${url}\n`);
  const expires = String(doc.data.attributes?.expiresAt ?? '-');
  return { data: { path: out, expiresAt: expires }, text: `wrote the claim link to ${out} (valid until ${expires})` };
}

export const claimLink: CommandDefinition = {
  group: 'users',
  name: 'claim-link',
  summary: 'Mint a claim link that gives a user without a credential their first one',
  arguments: [USER_ARGUMENT],
  options: [
    TENANT_OPTION,
    { flags: '--out <path>', description: 'write the link to this new 0600 file instead of standard output' },
    { flags: '--yes', description: 'do not ask first' },
  ],
  dangerous: true,
  requiresSession: true,
  examples: [
    {
      command: 'kelta users claim-link <email> --out <file> --yes',
      description: 'mint a claim link into a new private file',
    },
  ],
  async run(ctx, args, options) {
    await confirm(ctx, options.yes === true, `Mint a claim link for ${args[0]}?`);
    const t = await target(ctx, args[0] as string, options);
    return mintClaimLink(ctx, t, stringOption(options, 'out'));
  },
};

export const signIns: CommandDefinition = {
  group: 'users',
  name: 'sign-ins',
  summary: "A user's sign-ins, successes and failures, newest first",
  arguments: [USER_ARGUMENT],
  options: LIST_OPTIONS,
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta users sign-ins <email> --max 20', description: "a user's latest sign-ins" }],
  async run(ctx, args, options) {
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const userId = await resolveUser(ctx, connection, args[0] as string, false);
    segment(userId, 'user id');
    const query = new URLSearchParams({
      'filter[category][eq]': 'sign-in',
      'filter[user][eq]': userId,
      sort: '-occurredAt',
    });
    return runList(ctx, connection, '/api/audit-events', query, options, [
      attribute('occurredAt'),
      attribute('eventType'),
      attribute('outcome'),
      attribute('reason'),
      ID,
    ]);
  },
};

export const USER_COMMANDS: readonly CommandDefinition[] = [invite, resetPassword, claimLink, signIns];
