/**
 * `kelta approve --digest <digest> -f <file>` (kn-dev spec p5/15 C14): a signed-in person approves
 * one plan digest, so a PAT (an agent through kn-mcp, or `kelta config` on a PAT profile) may apply
 * that plan's destructive steps (spec p2/31 R50). The file holds one plan request: the attributes
 * of `POST /api/admin/config/plans` (files form, items form or bundle); `-` is standard input.
 *
 * The request is planned first and its plan printed as `kelta config … apply` prints it (spec p5/20
 * C16). A plan whose digest is not `--digest` is `PLAN_CHANGED`: the tenant moved, so the agent
 * plans again. With no terminal and no `--yes` it is `CONFIRMATION_REQUIRED` before any request. A
 * PAT is refused by the server (the edge's `credential-issuance` tag and core), printed as its
 * error.
 *
 * `kelta approve <plan-id>` (kn-dev spec p8/06 R13), `kelta approve <plan-id> --reject` and
 * `kelta approve --list` carry out, withdraw and list operation plans: `approvePlan.ts`.
 */
import { readFileSync, statSync } from 'node:fs';

import { type CommandDefinition, type Context, confirm, stringOption } from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { CliError } from '../errors.ts';
import { approvePlan, listPlans, rejectPlan } from './approvePlan.ts';
import { MAX_FILE_BYTES } from './config/apply.ts';
import { planText, shownPlan } from './config/output.ts';
import { PLANS, planOf, post } from './config/plan.ts';

export const APPROVALS = '/api/admin/config/approvals';

const DIGEST = /^[0-9a-f]{64}$/;

function refuse(detail: string): CliError {
  return new CliError('INVALID_ARGUMENTS', detail);
}

/** The plan request in `file` (`-`: standard input, read once), at most 32 MiB, as a JSON object. */
export async function readPlanRequest(ctx: Context, file: string): Promise<Record<string, unknown>> {
  const name = file === '-' ? 'standard input' : file;
  let text: string;
  if (file === '-') text = await ctx.rt.io.readStdin();
  else {
    try {
      if (statSync(file).size > MAX_FILE_BYTES) throw refuse(`${file} is over 32 MiB`);
      text = readFileSync(file, 'utf-8');
    } catch (error) {
      if (error instanceof CliError) throw error;
      throw refuse(`-f ${file}: ${error instanceof Error ? error.message : String(error)}`);
    }
  }
  if (Buffer.byteLength(text, 'utf-8') > MAX_FILE_BYTES) throw refuse(`${name} is over 32 MiB`);
  let value: unknown;
  try {
    value = JSON.parse(text);
  } catch {
    throw refuse(`${name} is not JSON`);
  }
  if (typeof value !== 'object' || value === null || Array.isArray(value)) {
    throw refuse(`${name} holds one plan request: a JSON object (the attributes of POST ${PLANS})`);
  }
  return value as Record<string, unknown>;
}

function attributesOf(document: unknown): Record<string, unknown> | null {
  const attributes = (document as { data?: { attributes?: unknown } } | null)?.data?.attributes;
  return typeof attributes === 'object' && attributes !== null ? (attributes as Record<string, unknown>) : null;
}

export const approve: CommandDefinition = {
  group: null,
  name: 'approve',
  summary: "Carry out an agent's operation plan as you, or approve a config plan's digest for a personal access token",
  arguments: [
    {
      name: 'plan-id',
      description: 'an operation plan to carry out at this terminal (the approveCommand an agent shows)',
      required: false,
    },
  ],
  options: [
    { flags: '--reject', description: 'withdraw the operation plan <plan-id> instead' },
    { flags: '--list', description: 'list your pending operation plans' },
    { flags: '--digest <digest>', description: 'the plan digest to approve (the hint of DESTRUCTIVE_NEEDS_SESSION)' },
    { flags: '-f, --file <file>', description: 'the plan request (JSON attributes of a config plan); - is stdin' },
    { flags: '--yes', description: 'do not ask first (the --digest form only: a plan id is confirmed at a terminal)' },
  ],
  dangerous: true,
  requiresSession: true,
  examples: [
    {
      command: 'kelta approve <plan-id>',
      description: "show an agent's operation plan, and carry it out as you after you type its id's first 8 characters",
    },
    { command: 'kelta approve <plan-id> --reject', description: 'withdraw the operation plan' },
    { command: 'kelta approve --list', description: 'your pending operation plans' },
    {
      command: 'kelta approve --digest <digest> -f <file> --yes',
      description: 'print the plan and approve its digest for a personal access token',
    },
    {
      command: 'kelta approve --digest <digest> -f - --yes',
      description: 'the plan request from standard input',
    },
  ],
  // A plan id is confirmed by typing at a terminal, never by --yes: no example of it carries --yes.
  asks: (args, options) => args.length === 0 && options.list !== true && options.yes !== true,
  async run(ctx, args, options) {
    const [id] = args;
    if (options.list === true) {
      if (id !== undefined || options.reject === true) throw refuse('--list takes no plan id and no --reject');
      return listPlans(ctx);
    }
    if (id !== undefined) {
      if (options.yes === true) {
        throw refuse('--yes is refused for a plan id: you confirm an operation plan by typing at a terminal');
      }
      if (stringOption(options, 'digest') !== undefined || stringOption(options, 'file') !== undefined) {
        throw refuse('a plan id takes no --digest and no -f');
      }
      return options.reject === true ? rejectPlan(ctx, id) : approvePlan(ctx, id);
    }
    if (options.reject === true) throw refuse('--reject withdraws a plan: kelta approve <plan-id> --reject');
    const digest = stringOption(options, 'digest');
    const file = stringOption(options, 'file');
    if (digest === undefined || !DIGEST.test(digest)) {
      throw refuse('--digest is a plan digest: 64 lowercase hexadecimal characters');
    }
    if (file === undefined) throw refuse('-f <file> holds the plan request; - is standard input');
    const yes = options.yes === true;
    const { io } = ctx.rt;
    // Refused before any request: the question needs the plan, so confirm() cannot be asked first.
    if (!yes && (!io.stdinIsTTY || !io.stderrIsTTY)) {
      throw new CliError('CONFIRMATION_REQUIRED', 'An approval asks first. Pass --yes to confirm without a terminal');
    }
    const request = await readPlanRequest(ctx, file);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const plan = planOf((await post(ctx, connection, PLANS, 'config-plans', request)).document);
    const shown = planText(plan, false);
    if (plan.digest !== digest) {
      throw new CliError(
        'PLAN_CHANGED',
        `the plan's digest is now ${plan.digest}, not ${digest}: the tenant moved since it was planned. Plan again`,
      );
    }
    await confirm(ctx, yes, `${shown}\nApprove this plan?`);
    const approved = await post(ctx, connection, APPROVALS, 'config-approvals', {
      ...request,
      planDigest: plan.digest,
    });
    const approval = attributesOf(approved.document);
    const expiresAt = approval?.expiresAt;
    if (typeof expiresAt !== 'string') throw new CliError('INVALID_RESPONSE', `POST ${APPROVALS} holds no expiresAt`);
    return {
      data: { plan: shownPlan(plan, false), approval },
      text: `${shown}\napproved: ${plan.digest} until ${expiresAt}`,
    };
  },
};
