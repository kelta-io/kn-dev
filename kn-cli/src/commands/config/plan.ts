/**
 * Plan, show, consent, apply (kn-dev spec p5/20 C16, C17): every write is one items request
 * planned (a read, spec p2/31 R10), printed, then applied with the plan's digest. An empty plan
 * sends no apply; a blocked one is `PLAN_BLOCKED`; `--dry-run` stops after the plan; a destructive
 * `apply` needs `--allow-destructive`. `409 PLAN_STALE` is never retried: the person consented to
 * the plan they saw.
 */
import type { Connection } from '../../auth/session.ts';
import { type Context, confirm, type Result } from '../../command.ts';
import { ApiFailure, CliError } from '../../errors.ts';
import { failureOf, sendApi } from '../../http/api.ts';
import { isBlocked, type Plan, planText, type Reference, stepLine, writeResult } from './output.ts';

export const PLANS = '/api/admin/config/plans';
export const APPLIES = '/api/admin/config/applies';

export interface ItemsRequest {
  items: Array<{ configType: string; content: Record<string, unknown> }>;
  deletes: Reference[];
  environment?: string;
}

export interface WriteOptions {
  verb: 'apply' | 'delete';
  yes: boolean;
  dryRun: boolean;
  allowDestructive: boolean;
  showValues: boolean;
  /** Checks of the plan before anything is shown or applied (C14). */
  check?: (plan: Plan) => void;
}

/**
 * C16: with no terminal and no `--yes` a write is refused before any request (`--dry-run` and
 * `--help` excepted). Read from the raw arguments, since the flags are only known after the
 * type's schema is read.
 */
export function refuseUnconfirmable(ctx: Context, args: readonly string[]): void {
  const { io } = ctx.rt;
  if (io.stdinIsTTY && io.stderrIsTTY) return;
  if (args.some((arg) => arg === '--yes' || arg === '--dry-run' || arg === '--help' || arg === '-h')) return;
  throw new CliError('CONFIRMATION_REQUIRED', 'A config write asks first. Pass --yes to confirm without a terminal');
}

function attributesOf(document: unknown): Record<string, unknown> | null {
  const data = (document as { data?: { attributes?: unknown } } | null)?.data;
  const attributes = data?.attributes;
  return typeof attributes === 'object' && attributes !== null ? (attributes as Record<string, unknown>) : null;
}

export function planOf(document: unknown): Plan {
  const attributes = attributesOf(document);
  if (attributes === null || typeof attributes.digest !== 'string' || !Array.isArray(attributes.steps)) {
    throw new CliError('INVALID_RESPONSE', `POST ${PLANS} holds no plan`);
  }
  return attributes as Plan;
}

export async function post(ctx: Context, connection: Connection, path: string, type: string, attributes: object) {
  const answer = await sendApi(ctx.rt, connection, ctx.verbose, {
    method: 'POST',
    path,
    body: JSON.stringify({ data: { type, attributes } }),
  });
  if (answer.status < 200 || answer.status >= 300) throw failureOf(answer);
  try {
    return { status: answer.status, document: JSON.parse(answer.text()) as unknown };
  } catch {
    throw new CliError('INVALID_RESPONSE', `POST ${path} is not JSON`);
  }
}

/**
 * C17: a PAT's destructive apply needs an approval; the error says how to get one: `kelta approve`
 * with the same plan request in a file (kn-dev spec p5/15 C14).
 */
function withApproveHint(error: unknown, digest: string): unknown {
  if (!(error instanceof ApiFailure) || !error.errors.some((e) => e.code === 'DESTRUCTIVE_NEEDS_SESSION')) return error;
  const hint = `kelta approve --digest ${digest} -f <file>`;
  return new ApiFailure(
    error.status,
    error.errors.map((e) => (e.code === 'DESTRUCTIVE_NEEDS_SESSION' ? { ...e, meta: { ...e.meta, hint } } : e)),
  );
}

export async function planThenApply(
  ctx: Context,
  connection: Connection,
  request: ItemsRequest,
  options: WriteOptions,
): Promise<Result> {
  const attributes = {
    ...(request.items.length > 0 ? { items: request.items } : {}),
    ...(request.deletes.length > 0 ? { deletes: request.deletes } : {}),
    ...(request.environment === undefined ? {} : { environment: request.environment }),
  };
  const plan = planOf((await post(ctx, connection, PLANS, 'config-plans', attributes)).document);
  options.check?.(plan);
  if (plan.empty || plan.steps.length === 0) return writeResult('unchanged', plan, null, options.showValues);
  if (isBlocked(plan)) {
    const blocked = plan.steps.filter((step) => step.blocked === true).map(stepLine);
    throw new CliError('PLAN_BLOCKED', `the plan is blocked: ${blocked.join('; ') || 'see the plan'}`);
  }
  if (options.dryRun) return writeResult('planned', plan, null, options.showValues);
  const destructive = plan.steps.filter((step) => step.destructive === true);
  if (options.verb === 'apply' && destructive.length > 0 && !options.allowDestructive) {
    throw new CliError(
      'DESTRUCTIVE_NOT_ALLOWED',
      `the plan has destructive steps: ${destructive.map(stepLine).join('; ')}. Pass --allow-destructive to apply it`,
    );
  }
  await confirm(ctx, options.yes, `${planText(plan, options.showValues)}\nApply this plan?`);
  const allowDestructive = options.verb === 'delete' || options.allowDestructive;
  let applied: { status: number; document: unknown };
  try {
    applied = await post(ctx, connection, APPLIES, 'config-applies', {
      ...attributes,
      planDigest: plan.digest,
      touchesAdministrators: plan.touchesAdministrators === true,
      ...(allowDestructive ? { allowDestructive: true } : {}),
    });
  } catch (error) {
    throw withApproveHint(error, plan.digest);
  }
  if (applied.status === 200) return writeResult('unchanged', plan, null, options.showValues);
  return writeResult('applied', plan, attributesOf(applied.document), options.showValues);
}
