/**
 * `kelta approve <plan-id>` (kn-dev spec p8/06 R13): a signed-in person carries out an operation
 * plan an agent drafted, on their own session.
 *
 * 1. A session profile only: a PAT profile or an environment connection is `PLAN_NEEDS_SESSION`
 *    (exit 1) before any request.
 * 2. A terminal on stdin and stdout, else `CONFIRMATION_REQUIRED` (exit 2) before any request;
 *    there is no `--yes`.
 * 3. The plan is read (`GET /api/operation-plans/{id}`).
 * 4. The request is built from the bundled `agent-tools.json` (`operationPlan.ts`), never from a URL,
 *    path or method in the row; an operation it does not know is `PLAN_UNKNOWN_OPERATION`. Its
 *    request digest is computed here and must equal the row's (`PLAN_CHANGED`).
 * 5. It prints the operation, the tenant, the method and path, the body, the records the body names
 *    (read as the person), and the note as the agent's text.
 * 6. A basis is planned again as the person (`PLAN_CHANGED` when it moved); a sandbox refresh is
 *    planned as the person and its digest put into the body.
 * 7. The person types the plan id's first eight characters; anything else is `NOT_CONFIRMED`.
 * 8. The request goes out on the session with `Kn-Operation-Plan: <id>`; the status is printed and a
 *    refusal is the server's error.
 *
 * `--reject` withdraws a plan; `--list` lists the person's pending plans.
 */
import type { Connection } from '../auth/session.ts';
import type { Context, Result } from '../command.ts';
import { resolveConnection } from '../config/resolve.ts';
import { CliError } from '../errors.ts';
import { failureOf, sendApi } from '../http/api.ts';
import type { Exchange } from '../http/fetch.ts';
import { sendIssuerPath } from '../http/issuer.ts';
import { planText } from './config/output.ts';
import { PLANS, planOf, post } from './config/plan.ts';
import {
  buildRequest,
  DIGEST_MEMBER,
  namedRecords,
  type PlannedRequest,
  plannableOperation,
  requestDigest,
} from './operationPlan.ts';
import { planRefresh, refreshExtras } from './sandbox.ts';
import { scheduleWords } from './scheduleWords.ts';
import { call, callList, callOne, type Resource } from './shared/request.ts';
import { segment, WIRE_ID } from './shared/segments.ts';

export const OPERATION_PLANS = '/api/operation-plans';
export const PLAN_HEADER = 'Kn-Operation-Plan';
const TENANT_MODULE_PLANS = '/api/tenant-module-plans';

/** How many leading characters of the plan id the person types. */
export const CONFIRM_LENGTH = 8;

interface PlanAttributes {
  operation: string;
  parameters: Record<string, unknown>;
  body: unknown;
  basis?: { kind: string; digest: string } | null;
  note: string;
  state: string;
  requestDigest: string;
  expiresAt?: string;
}

function planId(raw: string): string {
  if (!WIRE_ID.test(raw)) throw new CliError('INVALID_ARGUMENTS', `'${raw}' is not an operation plan id`);
  return raw;
}

/** The session connection, else `PLAN_NEEDS_SESSION` before any request. */
async function sessionConnection(ctx: Context): Promise<Connection> {
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  if (connection.profile === null || connection.profile.method === 'pat') {
    throw new CliError(
      'PLAN_NEEDS_SESSION',
      'an operation plan is carried out as you: sign in with `kelta auth login` and use that profile',
    );
  }
  return connection;
}

function attributesOfPlan(resource: Resource): PlanAttributes {
  const a = resource.attributes ?? {};
  const parameters = a.parameters;
  if (
    typeof a.operation !== 'string' ||
    typeof a.state !== 'string' ||
    typeof a.requestDigest !== 'string' ||
    typeof parameters !== 'object' ||
    parameters === null ||
    Array.isArray(parameters)
  ) {
    throw new CliError('INVALID_RESPONSE', `the operation plan ${resource.id} is not a plan`);
  }
  return {
    operation: a.operation,
    parameters: parameters as Record<string, unknown>,
    body: a.body ?? null,
    basis: (a.basis as PlanAttributes['basis']) ?? null,
    note: typeof a.note === 'string' ? a.note : '',
    state: a.state,
    requestDigest: a.requestDigest,
    ...(typeof a.expiresAt === 'string' ? { expiresAt: a.expiresAt } : {}),
  };
}

/** The tenant the profile names: its id from `GET /api/me`. */
async function tenantIdOf(ctx: Context, connection: Connection): Promise<string> {
  const me = await callOne(ctx, connection, { method: 'GET', path: '/api/me' });
  const tenant = (me.data.relationships?.tenant?.data ?? null) as { id?: unknown } | null;
  if (typeof tenant?.id !== 'string') throw new CliError('INVALID_RESPONSE', 'GET /api/me names no tenant');
  return tenant.id;
}

function changed(detail: string): CliError {
  return new CliError('PLAN_CHANGED', `${detail}. Ask the agent to draft the plan again`);
}

function attributesIn(body: unknown): Record<string, unknown> | null {
  const attributes = (body as { data?: { attributes?: unknown } } | null)?.data?.attributes;
  return typeof attributes === 'object' && attributes !== null && !Array.isArray(attributes)
    ? (attributes as Record<string, unknown>)
    : null;
}

/** R11: the basis planned again as the person, printed; the body to send (a sandbox refresh gains its digest). */
async function planBasis(
  ctx: Context,
  connection: Connection,
  plan: PlanAttributes,
  request: PlannedRequest,
): Promise<{ text: string | null; body: unknown }> {
  const operation = request.operation.operationId;
  const attributes = attributesIn(plan.body);
  if (operation === 'applyConfigTree' || operation === 'applyTenantModulePlan') {
    const kind = operation === 'applyConfigTree' ? 'config' : 'tenant-module';
    if (plan.basis?.kind !== kind || attributes === null) {
      throw new CliError('INVALID_RESPONSE', `a ${operation} plan holds a ${kind} basis and an apply body`);
    }
    const sent = attributes[DIGEST_MEMBER];
    let digest: string;
    let text: string;
    if (kind === 'config') {
      const { planDigest: _d, allowDestructive: _a, touchesAdministrators: _t, ...planRequest } = attributes;
      const config = planOf((await post(ctx, connection, PLANS, 'config-plans', planRequest)).document);
      digest = config.digest;
      text = planText(config, false);
    } else {
      const data = (plan.body as { data: { relationships?: unknown } }).data;
      const { operation: moduleOperation, removeData } = attributes;
      const doc = await callOne(ctx, connection, {
        method: 'POST',
        path: TENANT_MODULE_PLANS,
        body: {
          data: {
            type: 'tenant-module-plans',
            attributes: { operation: moduleOperation, ...(removeData === undefined ? {} : { removeData }) },
            relationships: data.relationships ?? {},
          },
        },
      });
      const module = doc.data.attributes ?? {};
      if (typeof module.digest !== 'string')
        throw new CliError('INVALID_RESPONSE', `POST ${TENANT_MODULE_PLANS} holds no plan`);
      digest = module.digest;
      text = moduleText(module);
    }
    if (digest !== plan.basis.digest || digest !== sent) {
      throw changed(
        `the ${kind} plan's digest is now ${digest}, not ${String(sent)}: the tenant moved since it was planned`,
      );
    }
    return { text, body: plan.body };
  }
  if (operation === 'refreshSandbox') {
    if (attributes === null) throw new CliError('INVALID_RESPONSE', 'a refreshSandbox plan holds a refresh body');
    const id = request.parameters.id;
    if (typeof id !== 'string') throw new CliError('INVALID_RESPONSE', 'a refreshSandbox plan names its sandbox');
    const refresh = await planRefresh(ctx, connection, id);
    const extras = refreshExtras(refresh);
    const body = plan.body as { data: Record<string, unknown> };
    return {
      text: extras === '' ? planText(refresh, false) : `${planText(refresh, false)}\n${extras}`,
      body: { ...body, data: { ...body.data, attributes: { ...attributes, [DIGEST_MEMBER]: refresh.digest } } },
    };
  }
  return { text: null, body: plan.body };
}

function moduleText(module: Record<string, unknown>): string {
  const lines = [
    `${String(module.operation)} ${String(module.moduleId ?? '')} ${String(module.fromVersion ?? '-')} -> ${String(module.toVersion ?? '-')}`,
  ];
  if (module.destructive === true) lines.push('destructive');
  const list = (value: unknown): unknown[] => (Array.isArray(value) ? value : []);
  for (const b of list(module.blockers)) lines.push(`blocker: ${JSON.stringify(b)}`);
  for (const w of list(module.warnings)) lines.push(`warning: ${JSON.stringify(w)}`);
  return lines.join('\n');
}

/** A record's display value as the person reads it. */
async function nameOf(ctx: Context, connection: Connection, type: string, id: string): Promise<string> {
  try {
    const doc = await callOne(ctx, connection, {
      method: 'GET',
      path: `/api/${segment(type, 'collection')}/${segment(id, 'record id')}`,
    });
    return displayOf(doc.data);
  } catch (error) {
    return `(not readable: ${error instanceof Error ? error.message : String(error)})`;
  }
}

/** R13 step 5: each record the body names, by its display value as the person reads it. */
async function recordLines(ctx: Context, connection: Connection, request: PlannedRequest, body: unknown) {
  const lines: string[] = [];
  for (const named of namedRecords(request.operation, body)) {
    const shown = await nameOf(ctx, connection, named.type, named.id);
    lines.push(`  ${named.pointer}: ${named.type} ${named.id}  ${shown}`);
  }
  return lines;
}

function displayOf(record: Resource): string {
  const label = record.meta?.displayLabel ?? record.meta?.label;
  if (typeof label === 'string' && label !== '') return label;
  const a = record.attributes ?? {};
  for (const name of ['displayName', 'name', 'email', 'label', 'key']) {
    if (typeof a[name] === 'string' && a[name] !== '') return a[name] as string;
  }
  return record.id;
}

async function send(ctx: Context, connection: Connection, request: PlannedRequest, id: string, body: unknown) {
  const req = {
    method: request.method,
    path: request.path,
    query: request.query,
    headers: { [PLAN_HEADER]: id },
    ...(body === null || body === undefined ? {} : { body: JSON.stringify(body) }),
  };
  return request.server === 'issuer'
    ? sendIssuerPath(ctx.rt, connection, ctx.verbose, req)
    : sendApi(ctx.rt, connection, ctx.verbose, req);
}

function answerOf(answer: Exchange): unknown {
  if (answer.body.byteLength === 0) return null;
  try {
    return JSON.parse(answer.text());
  } catch {
    return null;
  }
}

export async function approvePlan(ctx: Context, raw: string): Promise<Result> {
  const id = planId(raw);
  const connection = await sessionConnection(ctx);
  const { io } = ctx.rt;
  if (!io.stdinIsTTY || !io.stdoutIsTTY) {
    throw new CliError(
      'CONFIRMATION_REQUIRED',
      'an operation plan is approved at a terminal: run kelta approve <plan-id> on a terminal (there is no --yes)',
    );
  }
  const resource = await callOne(ctx, connection, { method: 'GET', path: `${OPERATION_PLANS}/${id}` });
  const plan = attributesOfPlan(resource.data);
  if (plan.state !== 'pending') {
    throw new CliError('PLAN_NOT_PENDING', `the operation plan ${id} is ${plan.state}, not pending`);
  }
  const operation = plannableOperation(plan.operation, plan.parameters);
  const request = buildRequest(operation, plan.parameters, connection.base.slug);
  const tenantId = await tenantIdOf(ctx, connection);
  const digest = requestDigest({
    tenantId,
    operation: operation.operationId,
    method: operation.method,
    pathTemplate: operation.path,
    parameters: request.parameters,
    body: plan.body,
  });
  if (digest !== plan.requestDigest) {
    throw changed(
      `the request this plan names has the digest ${digest} here, not ${plan.requestDigest}: the plan does not match the request kelta would send`,
    );
  }
  const records = await recordLines(ctx, connection, request, plan.body);
  const basis = await planBasis(ctx, connection, plan, request);
  const words =
    operation.operationId === 'createReportSchedule'
      ? await scheduleWords(
          plan.body,
          async (type, id) => `${JSON.stringify(await nameOf(ctx, connection, type, id))} (${id})`,
        )
      : null;
  const target =
    request.server === 'issuer'
      ? `the issuer of ${connection.base.slug}`
      : `${connection.base.origin}/${connection.base.slug}`;
  const lines = [
    `operation: ${operation.operationId}${operation.summary === '' ? '' : ` — ${operation.summary}`}`,
    `tenant:    ${connection.base.slug} (${tenantId}) at ${connection.base.origin}`,
    `request:   ${request.method} ${request.path}${request.query === '' ? '' : `?${request.query}`}  (${target})`,
    `body:      ${plan.body === null ? '(none)' : JSON.stringify(basis.body, null, 2)}`,
    ...(words === null ? [] : ['in words:', ...words.map((line) => `  ${line}`)]),
    ...(records.length > 0 ? ['records it names:', ...records] : []),
    ...(basis.text === null ? [] : ['plan, as computed for you now:', basis.text]),
    "the agent's note (the agent's text, not Kelta's):",
    plan.note === '' ? '  (none)' : plan.note.replace(/^/gm, '  | '),
    ...(plan.expiresAt === undefined ? [] : [`expires:   ${plan.expiresAt}`]),
  ];
  io.err(`${lines.join('\n')}\n`);
  const expected = id.slice(0, CONFIRM_LENGTH);
  const typed = await io.readLine(`To carry this out as you, type the plan id's first ${CONFIRM_LENGTH} characters: `);
  if (typed.trim().toLowerCase() !== expected) {
    throw new CliError('NOT_CONFIRMED', 'not confirmed: nothing was sent');
  }
  const answer = await send(ctx, connection, request, id, basis.body);
  if (answer.status < 200 || answer.status >= 300) throw failureOf(answer);
  return {
    data: { plan: id, operation: operation.operationId, status: answer.status, answer: answerOf(answer) },
    text: `${operation.operationId}: HTTP ${answer.status}`,
  };
}

export async function rejectPlan(ctx: Context, raw: string): Promise<Result> {
  const id = planId(raw);
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  const doc = await call(ctx, connection, {
    method: 'PATCH',
    path: `${OPERATION_PLANS}/${id}`,
    body: { data: { type: 'operation-plans', id, attributes: { state: 'withdrawn' } } },
  });
  return { data: doc, text: `withdrawn: ${id}` };
}

export async function listPlans(ctx: Context): Promise<Result> {
  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  const me = await callOne(ctx, connection, { method: 'GET', path: '/api/me' });
  const query = new URLSearchParams({ 'filter[state]': 'pending' });
  const list = await callList(ctx, connection, { method: 'GET', path: OPERATION_PLANS, query });
  const mine = list.data.filter((p) => {
    const by = p.relationships?.requestedBy?.data as { id?: unknown } | undefined;
    return by?.id === me.data.id;
  });
  const lines = mine.map((p) => {
    const a = p.attributes ?? {};
    return `${p.id}  ${String(a.operation)}  expires ${String(a.expiresAt ?? '-')}`;
  });
  return { data: mine, text: lines.length === 0 ? 'No pending plans.' : lines.join('\n') };
}
