/**
 * `kelta reports export` (kn-dev spec p11/07 R21): asks for a file of the report, waits for it as
 * `--wait` waits for a flow run, and writes it as it arrives. An interrupt or a timeout stops the
 * waiting, never the file: the server keeps it a short while (spec p11/05 R15).
 */
import path from 'node:path';

import type { Connection } from '../../auth/session.ts';
import { type CommandDefinition, type Context, type Result, stringOption } from '../../command.ts';
import { resolveConnection } from '../../config/resolve.ts';
import { CliError } from '../../errors.ts';
import { downloadApi } from '../../http/api.ts';
import { delayAfter, timeoutOf } from '../flowRuns/wait.ts';
import { checkNewFile, writeWholeFile } from '../shared/files.ts';
import { assignment, listOption } from '../shared/input.ts';
import { attributesOf, callOne, type Resource } from '../shared/request.ts';
import { segment } from '../shared/segments.ts';
import { parametersOf } from './params.ts';
import { datasetOf, type Report, readReport } from './resolve.ts';

const MEDIA_TYPES = {
  pdf: 'application/pdf',
  xlsx: 'application/vnd.openxmlformats-officedocument.spreadsheetml.sheet',
  csv: 'text/csv',
} as const;
type Format = keyof typeof MEDIA_TYPES;

function formatOf(options: Readonly<Record<string, unknown>>): Format {
  const raw = stringOption(options, 'format');
  if (raw !== undefined && Object.hasOwn(MEDIA_TYPES, raw)) return raw as Format;
  throw new CliError('INVALID_ARGUMENTS', '--format is pdf, xlsx or csv');
}

/** A CSV holds one data set; the other formats hold them all. */
function datasetFor(report: Report, format: Format, asked: string | undefined): string | undefined {
  if (asked !== undefined) return datasetOf(report, asked);
  if (format !== 'csv' || report.datasets.length < 2) return undefined;
  const keys = report.datasets.map((dataset) => dataset.key).join(', ');
  throw new CliError('INVALID_ARGUMENTS', `a CSV holds one data set; pass --dataset with one of ${keys}`);
}

interface Problem {
  code?: string;
  of?: string;
  limit?: number;
}

/** Why a file failed, in words (spec p11/05 R14, R19). */
function reason(problem: Problem | undefined): string {
  switch (problem?.code) {
    case 'REPORT_FILE_TOO_LARGE':
      return problem.limit === undefined || problem.of === 'content' || problem.of === undefined
        ? 'it is too large for one file; choose a shorter period or another format'
        : `it has more than ${problem.limit} ${problem.of}; choose a shorter period or another format`;
    case 'REPORT_FILE_NOT_ALLOWED':
      return 'what you can open changed since you asked';
    case 'REPORT_INVALID':
      return 'the report no longer works';
    case 'QUERY_TIMEOUT':
      return 'the report took too long';
    default:
      return 'try again';
  }
}

/** The file `id` once it is made. */
async function made(
  ctx: Context,
  connection: Connection,
  id: string,
  seconds: number,
  signal: AbortSignal,
): Promise<Resource> {
  const ends = ctx.rt.now() + seconds * 1000;
  let delay: number | null = null;
  for (;;) {
    delay = delayAfter(delay);
    const remaining = ends - ctx.rt.now();
    if (remaining <= 0) {
      throw new CliError('WAIT_TIMEOUT', `the file ${id} is not made after ${seconds} s; it goes on`, { fileId: id });
    }
    await ctx.rt.sleep(Math.min(delay, remaining));
    signal.throwIfAborted();
    const { data } = await callOne(ctx, connection, { method: 'GET', path: `/api/report-files/${segment(id, 'id')}` });
    const { status, problem } = attributesOf(data) as { status?: string; problem?: Problem };
    if (status === 'completed') return data;
    if (status === 'failed') {
      throw new CliError('REPORT_FILE_FAILED', `the file could not be made: ${reason(problem)}`, {
        fileId: id,
        ...(problem === undefined ? {} : { problem }),
      });
    }
  }
}

/** Streams the file `file` to `out`; fewer bytes than it has are a failure, and nothing is left. */
async function fetchFile(
  ctx: Context,
  connection: Connection,
  file: Resource,
  format: Format,
  out: string,
  signal: AbortSignal,
): Promise<number> {
  const size = attributesOf(file).bytes;
  let written = 0;
  await writeWholeFile(out, async (write) => {
    const request = {
      path: `/api/report-files/${segment(file.id, 'id')}/content`,
      accept: MEDIA_TYPES[format],
      signal,
    };
    await downloadApi(ctx.rt, connection, ctx.verbose, request, (chunk) => {
      write(chunk);
      written += chunk.byteLength;
    });
    if (typeof size === 'number' && size !== written) {
      throw new CliError('INVALID_RESPONSE', `${written} of the file's ${size} bytes arrived; nothing is kept`);
    }
  });
  return written;
}

async function run(ctx: Context, args: readonly string[], options: Readonly<Record<string, unknown>>): Promise<Result> {
  const format = formatOf(options);
  const outRaw = stringOption(options, 'out');
  if (outRaw === undefined || outRaw === '') throw new CliError('INVALID_ARGUMENTS', '--out <file> is required');
  const asked = stringOption(options, 'dataset');
  if (asked !== undefined && format !== 'csv') {
    throw new CliError('INVALID_ARGUMENTS', '--dataset is for --format csv: the other formats hold every data set');
  }
  const given = listOption(options, 'param').map((raw) => assignment(raw, '--param'));
  const timeout = timeoutOf(options);
  const out = path.resolve(ctx.rt.process.cwd(), outRaw);
  // Before a file is asked for: each one counts against the person's hour (spec p11/05 R19).
  checkNewFile(out);

  const connection = resolveConnection(ctx.rt, ctx.verbose, ctx.profile);
  const report = await readReport(ctx, connection, args[0] as string);
  const dataset = datasetFor(report, format, asked);
  const parameters = parametersOf(report, given);
  const timeZone = ctx.rt.timeZone();

  const interrupt = new AbortController();
  const undo = ctx.rt.process.onInterrupt(() => interrupt.abort());
  let id: string | null = null;
  try {
    const asking = await callOne(ctx, connection, {
      method: 'POST',
      path: '/api/report-files',
      body: {
        data: {
          type: 'report-files',
          attributes: {
            format,
            parameters,
            ...(dataset === undefined ? {} : { dataset }),
            ...(timeZone === null ? {} : { timeZone }),
          },
          relationships: { report: { data: { type: 'reports', id: report.id } } },
        },
      },
    });
    id = asking.data.id;
    if (ctx.output === 'text') ctx.rt.io.err(`making the file ${id}; waiting\n`);
    const file = await made(ctx, connection, id, timeout, interrupt.signal);
    const bytes = await fetchFile(ctx, connection, file, format, out, interrupt.signal);
    return {
      data: { file: out, bytes, format, fileId: id, reportId: report.id },
      text: `wrote ${bytes} bytes to ${out}`,
    };
  } catch (error) {
    if (!interrupt.signal.aborted) throw error;
    throw new CliError('WAIT_INTERRUPTED', 'stopped; nothing is written', id === null ? {} : { fileId: id });
  } finally {
    undo();
  }
}

export const exportReport: CommandDefinition = {
  group: 'reports',
  name: 'export',
  summary: 'Make a file of a report and write it',
  arguments: [{ name: 'report', description: "the report's name or id", required: true }],
  options: [
    { flags: '--format <format>', description: 'pdf, xlsx or csv (required)' },
    { flags: '--out <file>', description: 'the file to write; an existing one is refused (required)' },
    {
      flags: '--param <key=value>',
      description: "one of the report's choices, typed by the report",
      repeat: true,
    },
    { flags: '--dataset <key>', description: 'csv: the data set to write, when the report has several' },
    { flags: '--timeout <seconds>', description: 'how long to wait for the file (default 300, at most 3600)' },
  ],
  dangerous: false,
  requiresSession: true,
  examples: [
    { command: 'kelta reports export <report> --format pdf --out <file>', description: 'a report as a PDF' },
    {
      command: 'kelta reports export <report> --format csv --dataset <key> --out <file>',
      description: 'one data set of a report as CSV',
    },
  ],
  run,
};
