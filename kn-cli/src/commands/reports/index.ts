/**
 * `kelta reports list|run|export|check` (kn-dev spec p11/07 R21): saved reports through the public
 * routes, as the signed-in person. A figure counts only the records they may open.
 */
import type { Connection } from '../../auth/session.ts';
import { type CommandDefinition, type Context, stringOption } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { CliError, EXIT } from '../../errors.ts';
import { assignment, listOption } from '../shared/input.ts';
import { attribute, type Column, LIST_OPTIONS, listResult, pagingOf, readList } from '../shared/lists.ts';
import { callList, callOne, type Resource } from '../shared/request.ts';
import { segment, WIRE_ID } from '../shared/segments.ts';
import { check } from './check.ts';
import { exportReport } from './export.ts';
import { parametersOf } from './params.ts';
import { datasetOf, myId, readReport, related } from './resolve.ts';
import { type Dataset, remarks, tables } from './tables.ts';

async function folderId(ctx: Context, connection: Connection, raw: string): Promise<string> {
  if (WIRE_ID.test(raw)) return raw;
  segment(raw, 'folder name');
  const query = new URLSearchParams({ 'filter[name][eq]': raw });
  const { data } = await callList(ctx, connection, { method: 'GET', path: '/api/report-folders', query });
  if (data[0] === undefined) throw new CliError('REPORT_FOLDER_NOT_FOUND', `no report folder is named '${raw}'`);
  return data[0].id;
}

/** The columns; a folder by its name, the one `--folder` takes. */
function columns(included: readonly Resource[]): Column[] {
  const folders = new Map(included.filter((r) => r.type === 'report-folders').map((r) => [r.id, r.attributes?.name]));
  return [
    { header: 'title', value: (r) => r.attributes?.displayName },
    attribute('name'),
    {
      header: 'whose',
      value: (r) => (r.attributes?.visibility === 'workspace' ? 'workspace' : r.attributes?.ownerName),
    },
    {
      header: 'folder',
      value: (r) => {
        const id = related(r, 'folder');
        return id === null ? null : (folders.get(id) ?? id);
      },
    },
    { header: 'last run', value: (r) => r.attributes?.lastRunAt },
  ];
}

export const list: CommandDefinition = {
  group: 'reports',
  name: 'list',
  summary: 'List the reports you can open, by title',
  arguments: [],
  options: [
    { flags: '--folder <name>', description: 'only the reports in this folder (name or id)' },
    { flags: '--mine', description: 'only your own' },
    ...LIST_OPTIONS,
  ],
  dangerous: false,
  requiresSession: true,
  examples: [{ command: 'kelta reports list --mine', description: 'your own reports' }],
  async run(ctx, _args, options) {
    const paging = pagingOf(options);
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const query = new URLSearchParams({ sort: 'displayName', include: 'folder' });
    const folder = stringOption(options, 'folder');
    if (folder !== undefined) query.set('filter[folder][eq]', await folderId(ctx, connection, folder));
    if (options.mine === true) query.set('filter[ownerId][eq]', await myId(ctx, connection));
    const outcome = await readList(ctx, connection, '/api/reports', query, paging);
    return listResult(outcome, columns((outcome.document as { included?: Resource[] }).included ?? []));
  },
};

export const run: CommandDefinition = {
  group: 'reports',
  name: 'run',
  summary: 'Run a report as you and print its tables',
  arguments: [{ name: 'report', description: "the report's name or id", required: true }],
  options: [
    {
      flags: '--param <key=value>',
      description:
        "one of the report's choices, typed by the report; a date range is a preset or from..to; null is none",
      repeat: true,
    },
    { flags: '--dataset <key>', description: 'run and print only this data set' },
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    { command: 'kelta reports run <report>', description: "a report's tables" },
    {
      command: 'kelta reports run <report> --param <key>=<value> --dataset <key> --output json',
      description: 'one data set, with a choice of yours, as JSON',
    },
  ],
  async run(ctx, args, options) {
    const given = listOption(options, 'param').map((raw) => assignment(raw, '--param'));
    const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
    const report = await readReport(ctx, connection, args[0] as string);
    const asked = stringOption(options, 'dataset');
    const dataset = asked === undefined ? undefined : datasetOf(report, asked);
    const parameters = parametersOf(report, given);
    const timeZone = ctx.rt.timeZone();
    const doc = await callOne(ctx, connection, {
      method: 'POST',
      path: '/api/report-runs',
      body: {
        data: {
          type: 'report-runs',
          attributes: {
            mode: 'live',
            parameters,
            ...(dataset === undefined ? {} : { datasets: [dataset] }),
            ...(timeZone === null ? {} : { timeZone }),
          },
          relationships: { report: { data: { type: 'reports', id: report.id } } },
        },
      },
    });
    const result = doc.included?.find((r) => r.type === 'report-results')?.attributes;
    if (!Array.isArray(result?.datasets)) throw new CliError('INVALID_RESPONSE', 'the run holds no result');
    const datasets = result.datasets as Dataset[];
    for (const remark of remarks(datasets)) ctx.rt.io.err(`${remark}\n`);
    return {
      data: result,
      text: tables(datasets),
      exitCode: datasets.some((one) => one.status === 'ok') ? EXIT.ok : EXIT.failure,
    };
  },
};

export const REPORT_COMMANDS: readonly CommandDefinition[] = [list, run, exportReport, check];
