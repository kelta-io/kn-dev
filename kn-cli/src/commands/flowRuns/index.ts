/**
 * `kelta flow-runs start|list|get|cancel|retry` (kn-dev spec p5/21 C15–C19): the flow-runs API of
 * spec p3/03. A launch and a retry are creates, a cancel is an update. A flow's definition is
 * slice 20's `kelta config flows …`.
 */
import type { Connection } from '../../auth/session.ts';
import { type CommandDefinition, type Context, confirm, type Result, stringOption } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { CliError } from '../../errors.ts';
import { assignment, listOption, readObject } from '../shared/input.ts';
import { attribute, ID, LIST_OPTIONS, readList, runList } from '../shared/lists.ts';
import { callList, callOne, type Resource } from '../shared/request.ts';
import { segment, WIRE_ID } from '../shared/segments.ts';
import { buildInput, type InputSchema } from './input.ts';
import { runText } from './text.ts';
import { timeoutOf, waitForRun } from './wait.ts';

const FLOW_FIELDS = 'name,active,inputSchema,trigger';

export interface Flow {
  id: string;
  name: string | null;
  inputSchema: InputSchema;
}

function flowOf(resource: Resource): Flow {
  const schema = resource.attributes?.inputSchema;
  return {
    id: resource.id,
    name: typeof resource.attributes?.name === 'string' ? resource.attributes.name : null,
    inputSchema:
      typeof schema === 'object' && schema !== null && !Array.isArray(schema) ? (schema as InputSchema) : null,
  };
}

/** C15: a flow's id, or its name resolved with `filter[name][eq]`; none is `FLOW_NOT_FOUND`. */
export async function resolveFlow(ctx: Context, connection: Connection, raw: string): Promise<Flow> {
  if (WIRE_ID.test(raw)) {
    const doc = await callOne(ctx, connection, {
      method: 'GET',
      path: `/api/flows/${segment(raw, 'flow id')}`,
      query: new URLSearchParams({ 'fields[flows]': FLOW_FIELDS }),
    });
    return flowOf(doc.data);
  }
  segment(raw, 'flow name');
  const query = new URLSearchParams({ 'filter[name][eq]': raw, 'fields[flows]': FLOW_FIELDS });
  const list = await callList(ctx, connection, { method: 'GET', path: '/api/flows', query });
  const found = list.data.find((f) => f.attributes?.name === raw) ?? list.data[0];
  if (found === undefined) throw new CliError('FLOW_NOT_FOUND', `no flow is named ${raw}`);
  return flowOf(found);
}

/** C17: `<collection>:<id>`. */
export function recordRef(raw: string): { type: string; id: string } {
  const at = raw.indexOf(':');
  if (at <= 0 || at === raw.length - 1)
    throw new CliError('INVALID_ARGUMENTS', `--record is <collection>:<id>: '${raw}'`);
  const type = raw.slice(0, at);
  const id = raw.slice(at + 1);
  segment(type, 'collection name');
  segment(id, 'record id');
  return { type, id };
}

const WAIT_OPTIONS = [
  { flags: '--wait', description: 'wait until the run is final; a failed or cancelled run exits 1' },
  { flags: '--timeout <seconds>', description: 'how long --wait waits (default 300, at most 3600)' },
] as const;

async function created(
  ctx: Context,
  connection: Connection,
  body: unknown,
  options: Readonly<Record<string, unknown>>,
  timeout: number,
): Promise<Result> {
  const doc = await callOne(ctx, connection, { method: 'POST', path: '/api/flow-runs', body });
  if (options.wait === true) {
    if (ctx.output === 'text') ctx.rt.io.err(`started run ${doc.data.id}; waiting\n`);
    return waitForRun(ctx, connection, doc.data.id, timeout);
  }
  return { data: doc, text: `started run ${doc.data.id} (${String(doc.data.attributes?.status ?? 'QUEUED')})` };
}

export const start: CommandDefinition = {
  group: 'flow-runs',
  name: 'start',
  summary: "Start a run of a flow, its input typed by the flow's inputSchema",
  arguments: [{ name: 'flow', description: "the flow's name or id", required: true }],
  options: [
    { flags: '--input <json>', description: 'the whole input: JSON, @file, or - for standard input' },
    {
      flags: '--set <key=value>',
      description: 'one input property, typed by the input schema (repeats)',
      repeat: true,
    },
    { flags: '--record <collection:id>', description: 'the record a record flow runs against' },
    { flags: '--test', description: 'a test run' },
    ...WAIT_OPTIONS,
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    {
      command: 'kelta flow-runs start <flow> --set <key>=<value> --wait',
      description: 'start a flow and wait for its outcome',
    },
    { command: 'kelta flow-runs start <flow> --input @<file>', description: 'start a flow with a JSON input' },
  ],
  async run(ctx, args, options) {
    const sets = listOption(options, 'set').map((raw) => assignment(raw, '--set'));
    const recordRaw = stringOption(options, 'record');
    const record = recordRaw === undefined ? null : recordRef(recordRaw);
    const timeout = timeoutOf(options);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const flow = await resolveFlow(ctx, connection, args[0] as string);
    const inputRaw = stringOption(options, 'input');
    const base = inputRaw === undefined ? {} : await readObject(ctx.rt, inputRaw, '--input');
    const input = buildInput(flow.inputSchema, base, sets);
    const relationships: Record<string, unknown> = { flow: { data: { type: 'flows', id: flow.id } } };
    if (record !== null) relationships.record = { data: record };
    const attributes: Record<string, unknown> = { input };
    if (options.test === true) attributes.test = true;
    return created(ctx, connection, { data: { type: 'flow-runs', attributes, relationships } }, options, timeout);
  },
};

const RUN_COLUMNS = [
  ID,
  attribute('status'),
  attribute('queuedAt'),
  attribute('finishedAt'),
  { header: 'flow', value: (r: Resource) => (r.relationships?.flow?.data as { id?: string } | null)?.id },
];

export const list: CommandDefinition = {
  group: 'flow-runs',
  name: 'list',
  summary: 'List runs, newest first',
  arguments: [],
  options: [
    { flags: '--flow <flow>', description: "only this flow's runs (name or id)" },
    { flags: '--status <status>', description: 'only runs in this status' },
    { flags: '--test', description: 'only test runs' },
    ...LIST_OPTIONS,
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    {
      command: 'kelta flow-runs list --flow <flow> --status FAILED --max 20',
      description: 'the latest failed runs of a flow',
    },
  ],
  async run(ctx, _args, options) {
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const query = new URLSearchParams({ sort: '-queuedAt' });
    const flowRaw = stringOption(options, 'flow');
    if (flowRaw !== undefined) query.set('filter[flow]', (await resolveFlow(ctx, connection, flowRaw)).id);
    const status = stringOption(options, 'status');
    if (status !== undefined) query.set('filter[status]', status);
    if (options.test === true) query.set('filter[test]', 'true');
    return runList(ctx, connection, '/api/flow-runs', query, options, RUN_COLUMNS);
  },
};

export const get: CommandDefinition = {
  group: 'flow-runs',
  name: 'get',
  summary: 'Show one run, and with --steps its step log',
  arguments: [{ name: 'id', description: 'the run id', required: true }],
  options: [{ flags: '--steps', description: "also read the run's every step" }],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta flow-runs get <run-id> --steps', description: 'one run with its steps' }],
  async run(ctx, args, options) {
    const id = segment(args[0] as string, 'run id');
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const doc = await callOne(ctx, connection, { method: 'GET', path: `/api/flow-runs/${id}` });
    if (options.steps !== true) return { data: doc, text: runText(doc.data) };
    const steps = await readList(ctx, connection, `/api/flow-runs/${id}/steps`, new URLSearchParams(), {
      all: true,
      max: 100_000,
      size: undefined,
    });
    const lines = steps.data.map((step) => {
      const a = step.attributes ?? {};
      return `  ${String(a.stateName ?? '-')}\t${String(a.status ?? '-')}\t${String(a.startedAt ?? '-')}`;
    });
    return {
      data: { ...doc, included: [...(doc.included ?? []), ...steps.data] },
      text: `${runText(doc.data)}\nsteps:\n${lines.length === 0 ? '  none' : lines.join('\n')}`,
    };
  },
};

export const cancel: CommandDefinition = {
  group: 'flow-runs',
  name: 'cancel',
  summary: 'Cancel a run that is not final',
  arguments: [{ name: 'id', description: 'the run id', required: true }],
  options: [{ flags: '--yes', description: 'do not ask before cancelling' }],
  dangerous: true,
  requiresSession: true,
  examples: [{ command: 'kelta flow-runs cancel <run-id> --yes', description: 'cancel a running flow run' }],
  async run(ctx, args, options) {
    const raw = args[0] as string;
    const id = segment(raw, 'run id');
    await confirm(ctx, options.yes === true, `Cancel the run ${raw}?`);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const doc = await callOne(ctx, connection, {
      method: 'PATCH',
      path: `/api/flow-runs/${id}`,
      body: { data: { type: 'flow-runs', id: raw, attributes: { status: 'CANCELLED' } } },
    });
    return { data: doc, text: `cancelled run ${doc.data.id}` };
  },
};

export const retry: CommandDefinition = {
  group: 'flow-runs',
  name: 'retry',
  summary: 'Retry a run as a new run (--mode full or from-failure)',
  arguments: [{ name: 'id', description: 'the run to retry', required: true }],
  options: [{ flags: '--mode <mode>', description: 'full (default) or from-failure' }, ...WAIT_OPTIONS],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta flow-runs retry <run-id> --wait', description: 'retry a failed run and wait' }],
  async run(ctx, args, options) {
    const raw = args[0] as string;
    segment(raw, 'run id');
    const mode = stringOption(options, 'mode') ?? 'full';
    if (mode !== 'full' && mode !== 'from-failure')
      throw new CliError('INVALID_ARGUMENTS', '--mode is full or from-failure');
    const timeout = timeoutOf(options);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const body = {
      data: {
        type: 'flow-runs',
        attributes: { mode },
        relationships: { retryOf: { data: { type: 'flow-runs', id: raw } } },
      },
    };
    return created(ctx, connection, body, options, timeout);
  },
};

export const FLOW_RUN_COMMANDS: readonly CommandDefinition[] = [start, list, get, cancel, retry];
