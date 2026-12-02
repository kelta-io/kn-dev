/**
 * `kelta sandbox list|show|create|refresh|archive` (kn-dev spec p6/03 → The setup page and the CLI):
 * the tenant's sandboxes through `/api/admin/sandboxes` (kn-protocol `openapi/core/sandboxes.yaml`).
 * Every write needs a signed-in session; the server refuses a personal access token
 * (`403 SANDBOX_NEEDS_SESSION`, C7) and the CLI prints that error as sent.
 *
 * - `create --wait` polls the row (1 s, doubling to 5 s) until `ACTIVE` (exit 0) or another final
 *   status (`SANDBOX_FAILED`, exit 1, with `failure.code`), or `--timeout` (`WAIT_TIMEOUT`, exit 1).
 * - `refresh` plans (`refresh-plans`, writes nothing), prints the plan as `kelta config` does plus
 *   the rebound principals and the exclusions, and applies (`refreshes`) the digest the person saw
 *   only with `--yes` or after they confirm on a terminal. A `409 PLAN_STALE` plans again, prints the
 *   new plan and exits 1 (`REFRESH_PLAN_STALE`): the person consented to the plan they saw.
 */
import type { Connection } from '../auth/session.ts';
import {
  type CommandDefinition,
  type Context,
  confirm,
  intOption,
  type Result,
  render,
  stringOption,
} from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { ApiFailure, CliError } from '../errors.ts';
import { isBlocked, type Plan, planText, stepLine, writeResult } from './config/output.ts';
import { delayAfter } from './flowRuns/wait.ts';
import { attribute, type Column, DEFAULT_MAX, LIST_OPTIONS, readList, runList } from './shared/lists.ts';
import { call, callOne, type Resource } from './shared/request.ts';
import { segment } from './shared/segments.ts';

export const SANDBOXES = '/api/admin/sandboxes';
export const STATUSES = ['PROVISIONING', 'ACTIVE', 'FAILED', 'ARCHIVING', 'ARCHIVED'] as const;
export const DEFAULT_TIMEOUT_S = 900;
const MAX_TIMEOUT_S = 3600;

const YES = { flags: '--yes', description: 'do not ask first' };

const COLUMNS: Column[] = [
  attribute('name'),
  attribute('slug'),
  attribute('status'),
  { header: 'failure', value: (r) => (r.attributes?.failure as { code?: unknown } | null | undefined)?.code },
  attribute('lastAppliedAt'),
  attribute('createdAt'),
];

export function sandboxPath(id: string, action?: string): string {
  const base = `${SANDBOXES}/${segment(id, 'sandbox id')}`;
  return action === undefined ? base : `${base}/${action}`;
}

/** C16's rule for a write that asks: with no terminal and no `--yes`, refused before any request. */
function refuseUnconfirmable(ctx: Context, yes: boolean, what: string): void {
  const { io } = ctx.rt;
  if (yes || (io.stdinIsTTY && io.stderrIsTTY)) return;
  throw new CliError('CONFIRMATION_REQUIRED', `${what} asks first. Pass --yes to confirm without a terminal`);
}

/** The row named `name`, read from every page (the list has no name filter). */
async function findSandbox(ctx: Context, connection: Connection, name: string): Promise<Resource> {
  const outcome = await readList(ctx, connection, SANDBOXES, new URLSearchParams(), {
    all: true,
    max: DEFAULT_MAX,
    size: undefined,
  });
  const found = outcome.data.find((row) => row.attributes?.name === name);
  if (found === undefined) {
    throw new CliError('SANDBOX_NOT_FOUND', `the tenant has no sandbox named '${name}'; sandbox list shows them`);
  }
  return found;
}

export function sandboxText(row: Resource): string {
  const a = row.attributes ?? {};
  const failure = a.failure as { code?: unknown; detail?: unknown } | null | undefined;
  const lines = [
    `name: ${String(a.name ?? '-')}`,
    `slug: ${String(a.slug ?? '-')}`,
    `status: ${String(a.status ?? '-')}`,
    `id: ${row.id}`,
    `sandboxTenantId: ${String(a.sandboxTenantId ?? '-')}`,
    `copyConfig: ${String(a.copyConfig ?? '-')}`,
  ];
  if (typeof a.description === 'string') lines.push(`description: ${a.description}`);
  if (failure !== null && failure !== undefined) {
    lines.push(`failure: ${String(failure.code ?? '-')}: ${String(failure.detail ?? '')}`);
  }
  for (const name of ['lastAppliedAt', 'lastApplyId', 'archivedAt', 'createdAt', 'updatedAt']) {
    if (a[name] !== null && a[name] !== undefined) lines.push(`${name}: ${String(a[name])}`);
  }
  return lines.join('\n');
}

export const listSandboxes: CommandDefinition = {
  group: 'sandbox',
  name: 'list',
  summary: "List the tenant's sandboxes, newest first",
  arguments: [],
  options: [{ flags: '--status <status>', description: `only this status (${STATUSES.join(', ')})` }, ...LIST_OPTIONS],
  dangerous: false,
  requiresSession: true,
  examples: [
    { command: 'kelta sandbox list', description: "the tenant's sandboxes" },
    { command: 'kelta sandbox list --status FAILED', description: 'the sandboxes whose last step failed' },
  ],
  async run(ctx, _args, options) {
    const query = new URLSearchParams();
    const status = stringOption(options, 'status');
    if (status !== undefined) {
      const upper = status.toUpperCase();
      if (!(STATUSES as readonly string[]).includes(upper)) {
        throw new CliError('INVALID_ARGUMENTS', `--status is one of ${STATUSES.join(', ')}`);
      }
      query.set('filter[status][eq]', upper);
    }
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    return runList(ctx, connection, SANDBOXES, query, options, COLUMNS);
  },
};

export const showSandbox: CommandDefinition = {
  group: 'sandbox',
  name: 'show',
  summary: 'Show one sandbox by name: its slug, status and last failure',
  arguments: [{ name: 'name', description: "the sandbox's name", required: true }],
  options: [],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta sandbox show <name>', description: "a sandbox's row" }],
  async run(ctx, args) {
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const row = await findSandbox(ctx, connection, args[0] as string);
    return { data: { data: row }, text: sandboxText(row) };
  },
};

/** `--wait`: polls the row until it leaves `PROVISIONING`, or `--timeout`. An interrupt stops the polling only. */
export async function waitForSandbox(
  ctx: Context,
  connection: Connection,
  id: string,
  timeoutSeconds: number,
): Promise<Result> {
  const ends = ctx.rt.now() + timeoutSeconds * 1000;
  let interrupted = false;
  const undo = ctx.rt.process.onInterrupt(() => {
    interrupted = true;
  });
  let delay: number | null = null;
  try {
    for (;;) {
      delay = delayAfter(delay);
      const remaining = ends - ctx.rt.now();
      if (remaining <= 0) {
        throw new CliError(
          'WAIT_TIMEOUT',
          `the sandbox ${id} is still provisioning after ${timeoutSeconds} s; it goes on`,
          { sandboxId: id },
        );
      }
      await ctx.rt.sleep(Math.min(delay, remaining));
      if (interrupted) {
        throw new CliError('WAIT_INTERRUPTED', `stopped waiting; the sandbox ${id} goes on provisioning`, {
          sandboxId: id,
        });
      }
      const doc = await callOne(ctx, connection, { method: 'GET', path: sandboxPath(id) });
      const status = String(doc.data.attributes?.status ?? '');
      if (status === 'PROVISIONING') continue;
      const result: Result = { data: doc, text: sandboxText(doc.data) };
      if (status === 'ACTIVE') return result;
      render(ctx, result);
      const code = (doc.data.attributes?.failure as { code?: unknown } | null | undefined)?.code;
      const failureCode = typeof code === 'string' ? code : null;
      throw new CliError(
        'SANDBOX_FAILED',
        status === 'FAILED'
          ? `the sandbox ${id} failed: ${failureCode ?? 'no failure code'}`
          : `the sandbox ${id} is ${status}, not ACTIVE`,
        { sandboxId: id, status, failureCode },
      );
    }
  } finally {
    undo();
  }
}

export const createSandbox: CommandDefinition = {
  group: 'sandbox',
  name: 'create',
  summary: "Create a sandbox: a child tenant with a copy of this tenant's configuration (a session only)",
  arguments: [{ name: 'name', description: 'the slug suffix: <tenant>--<name>', required: true }],
  options: [
    { flags: '--description <text>', description: 'a description (at most 500 characters)' },
    { flags: '--empty', description: 'copy no configuration: the sandbox holds only the core package' },
    { flags: '--wait', description: 'wait until it is ACTIVE; a failed sandbox exits 1' },
    {
      flags: '--timeout <seconds>',
      description: `how long --wait waits (default ${DEFAULT_TIMEOUT_S}, at most ${MAX_TIMEOUT_S})`,
    },
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    { command: 'kelta sandbox create <name> --wait', description: 'create a sandbox and wait until it is ACTIVE' },
    {
      command: 'kelta sandbox create <name> --empty --description <text>',
      description: 'a sandbox with only the core package',
    },
  ],
  async run(ctx, args, options) {
    const name = args[0] as string;
    const timeout = intOption(options, 'timeout', '--timeout', 1, MAX_TIMEOUT_S, DEFAULT_TIMEOUT_S);
    const description = stringOption(options, 'description');
    const attributes = {
      name,
      ...(description === undefined ? {} : { description }),
      ...(options.empty === true ? { copyConfig: false } : {}),
    };
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const doc = await callOne(ctx, connection, {
      method: 'POST',
      path: SANDBOXES,
      body: { data: { type: 'sandboxes', attributes } },
    });
    if (options.wait !== true) return { data: doc, text: sandboxText(doc.data) };
    if (ctx.output === 'text') ctx.rt.io.err(`creating ${String(doc.data.attributes?.slug ?? name)}; waiting\n`);
    return waitForSandbox(ctx, connection, doc.data.id, timeout);
  },
};

/** A refresh plan: spec p2/31's plan plus `rebound`, `excludedTypes` and `excludedSettings`. */
export function refreshPlanOf(document: unknown): Plan {
  const attributes = (document as { data?: { attributes?: unknown } } | null)?.data?.attributes as
    | Record<string, unknown>
    | undefined;
  if (attributes === undefined || typeof attributes.digest !== 'string' || !Array.isArray(attributes.steps)) {
    throw new CliError('INVALID_RESPONSE', 'the refresh plan holds no plan');
  }
  return attributes as Plan;
}

/** The lines a refresh adds to a config plan: each rebound principal (no value) and the exclusions. */
export function refreshExtras(plan: Plan): string {
  const lines: string[] = [];
  const rebound = Array.isArray(plan.rebound) ? (plan.rebound as Array<Record<string, unknown>>) : [];
  for (const r of rebound) lines.push(`rebound: ${String(r.type)} ${String(r.key)} ${String(r.path)}`);
  const list = (value: unknown): string[] => (Array.isArray(value) ? value.map(String) : []);
  const types = list(plan.excludedTypes);
  const settings = list(plan.excludedSettings);
  if (types.length > 0) lines.push(`excluded types: ${types.join(', ')}`);
  if (settings.length > 0) lines.push(`excluded settings: ${settings.join(', ')}`);
  return lines.join('\n');
}

function refreshResult(outcome: 'applied' | 'unchanged' | 'planned', plan: Plan, apply: unknown): Result {
  const result = writeResult(outcome, plan, apply, false);
  const extras = refreshExtras(plan);
  return { data: result.data, text: extras === '' ? result.text : `${result.text}\n${extras}` };
}

export async function planRefresh(ctx: Context, connection: Connection, id: string): Promise<Plan> {
  const doc = await call(ctx, connection, {
    method: 'POST',
    path: sandboxPath(id, 'refresh-plans'),
    body: { data: { type: 'sandbox-refresh-plans' } },
  });
  return refreshPlanOf(doc);
}

function isStale(error: unknown): boolean {
  return error instanceof ApiFailure && error.status === 409 && error.errors.some((e) => e.code === 'PLAN_STALE');
}

export const refreshSandbox: CommandDefinition = {
  group: 'sandbox',
  name: 'refresh',
  summary: "Copy this tenant's configuration onto a sandbox again: plan, show, then apply (the owner)",
  arguments: [{ name: 'name', description: "the sandbox's name", required: true }],
  options: [
    { flags: '--plan-only', description: 'print the plan and stop' },
    { flags: '--allow-destructive', description: "apply a plan that deletes or replaces the sandbox's own changes" },
    YES,
  ],
  dangerous: true,
  requiresSession: true,
  examples: [
    { command: 'kelta sandbox refresh <name> --plan-only', description: 'what a refresh would change' },
    {
      command: 'kelta sandbox refresh <name> --allow-destructive --yes',
      description: "refresh, replacing the sandbox's own changes",
    },
  ],
  asks: (_args, options) => options.planOnly !== true,
  async run(ctx, args, options) {
    const name = args[0] as string;
    const planOnly = options.planOnly === true;
    const yes = options.yes === true;
    const allowDestructive = options.allowDestructive === true;
    if (!planOnly) refuseUnconfirmable(ctx, yes, 'A refresh');
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const row = await findSandbox(ctx, connection, name);
    const plan = await planRefresh(ctx, connection, row.id);
    if (plan.empty || plan.steps.length === 0) return refreshResult('unchanged', plan, null);
    if (planOnly) return refreshResult('planned', plan, null);
    if (isBlocked(plan)) {
      render(ctx, refreshResult('planned', plan, null));
      const blocked = plan.steps.filter((step) => step.blocked === true).map(stepLine);
      throw new CliError('PLAN_BLOCKED', `the plan is blocked: ${blocked.join('; ') || 'see the plan'}`);
    }
    const destructive = plan.steps.filter((step) => step.destructive === true);
    if (destructive.length > 0 && !allowDestructive) {
      render(ctx, refreshResult('planned', plan, null));
      throw new CliError(
        'DESTRUCTIVE_NOT_ALLOWED',
        `the plan has destructive steps: ${destructive.map(stepLine).join('; ')}. Pass --allow-destructive to apply it`,
      );
    }
    const extras = refreshExtras(plan);
    const shown = extras === '' ? planText(plan, false) : `${planText(plan, false)}\n${extras}`;
    await confirm(ctx, yes, `${shown}\nApply this refresh to ${String(row.attributes?.slug ?? name)}?`);
    let applied: { data?: unknown; meta?: { outcome?: unknown } } | null;
    try {
      applied = await call(ctx, connection, {
        method: 'POST',
        path: sandboxPath(row.id, 'refreshes'),
        body: {
          data: {
            type: 'sandbox-refreshes',
            attributes: {
              planDigest: plan.digest,
              touchesAdministrators: plan.touchesAdministrators === true,
              allowDestructive,
            },
          },
        },
      });
    } catch (error) {
      if (!isStale(error)) throw error;
      const fresh = await planRefresh(ctx, connection, row.id);
      render(ctx, refreshResult('planned', fresh, null));
      throw new CliError(
        'REFRESH_PLAN_STALE',
        'the sandbox or this tenant changed since the plan; the new plan is printed. Run sandbox refresh again to apply it',
        { currentPlanDigest: fresh.digest },
      );
    }
    if (applied === null || applied.data === null || applied.data === undefined) {
      return refreshResult('unchanged', plan, null);
    }
    const apply = (applied.data as { attributes?: unknown }).attributes ?? null;
    return refreshResult('applied', plan, apply);
  },
};

export const archiveSandbox: CommandDefinition = {
  group: 'sandbox',
  name: 'archive',
  summary: 'Archive a sandbox: its tenant is decommissioned and its slug stays taken (a session only)',
  arguments: [{ name: 'name', description: "the sandbox's name", required: true }],
  options: [YES],
  dangerous: true,
  requiresSession: true,
  examples: [{ command: 'kelta sandbox archive <name> --yes', description: 'archive a sandbox' }],
  async run(ctx, args, options) {
    const name = args[0] as string;
    const yes = options.yes === true;
    refuseUnconfirmable(ctx, yes, 'An archive');
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const row = await findSandbox(ctx, connection, name);
    const slug = String(row.attributes?.slug ?? name);
    await confirm(ctx, yes, `Archive the sandbox ${slug}? Its tenant is decommissioned; this cannot be undone.`);
    const doc = await callOne(ctx, connection, {
      method: 'POST',
      path: sandboxPath(row.id, 'archives'),
      body: { data: { type: 'sandbox-archives' } },
    });
    return { data: doc, text: `archiving ${slug}\n${sandboxText(doc.data)}` };
  },
};

export const SANDBOX_COMMANDS: readonly CommandDefinition[] = [
  listSandboxes,
  showSandbox,
  createSandbox,
  refreshSandbox,
  archiveSandbox,
];
