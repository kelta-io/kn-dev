/**
 * `--wait` (kn-dev spec p5/21 C18): polls the run at 1 s, doubling to at most 5 s, until it is
 * `SUCCEEDED`, `FAILED` or `CANCELLED`, or `--timeout`. A `WAITING` run is not final. An interrupt
 * stops the polling, never the run.
 */
import type { Connection } from '../../auth/session.ts';
import type { Context, Result } from '../../command.ts';
import { intOption, render } from '../../command.ts';
import { CliError } from '../../errors.ts';
import { callOne, type ResourceDocument } from '../shared/request.ts';
import { segment } from '../shared/segments.ts';
import { runText } from './text.ts';

export const FINAL = new Set(['SUCCEEDED', 'FAILED', 'CANCELLED']);
export const DEFAULT_TIMEOUT_S = 300;

export function timeoutOf(options: Readonly<Record<string, unknown>>): number {
  return intOption(options, 'timeout', '--timeout', 1, 3600, DEFAULT_TIMEOUT_S);
}

/** The delays between polls: 1 s, 2 s, 4 s, then 5 s. */
export function delayAfter(previousMs: number | null): number {
  return previousMs === null ? 1000 : Math.min(previousMs * 2, 5000);
}

export async function waitForRun(
  ctx: Context,
  connection: Connection,
  runId: string,
  timeoutSeconds: number,
): Promise<Result> {
  const path = `/api/flow-runs/${segment(runId, 'run id')}`;
  const query = new URLSearchParams({ 'fields[flow-runs]': 'status,output,error,waiting,finishedAt' });
  const ends = ctx.rt.now() + timeoutSeconds * 1000;
  let interrupted = false;
  const undo = ctx.rt.process.onInterrupt(() => {
    interrupted = true;
  });
  let delay: number | null = null;
  let lastWaiting = '';
  try {
    for (;;) {
      delay = delayAfter(delay);
      const remaining = ends - ctx.rt.now();
      if (remaining <= 0) {
        throw new CliError('WAIT_TIMEOUT', `the run ${runId} is not final after ${timeoutSeconds} s; it goes on`, {
          runId,
        });
      }
      await ctx.rt.sleep(Math.min(delay, remaining));
      if (interrupted) {
        throw new CliError('WAIT_INTERRUPTED', `stopped waiting; the run ${runId} goes on`, { runId });
      }
      const doc: ResourceDocument = await callOne(ctx, connection, { method: 'GET', path, query });
      const status = String(doc.data.attributes?.status ?? '');
      if (FINAL.has(status)) return finalResult(ctx, doc, runId, status);
      if (status === 'WAITING' && ctx.output === 'text') {
        const waiting = JSON.stringify(doc.data.attributes?.waiting ?? null);
        if (waiting !== lastWaiting) ctx.rt.io.err(`waiting: ${waiting}\n`);
        lastWaiting = waiting;
      }
    }
  } finally {
    undo();
  }
}

function finalResult(ctx: Context, doc: ResourceDocument, runId: string, status: string): Result {
  const result: Result = { data: doc, text: runText(doc.data) };
  if (status === 'SUCCEEDED') return result;
  render(ctx, result);
  if (status === 'FAILED') {
    throw new CliError(
      'FLOW_RUN_FAILED',
      `the run ${runId} failed: ${JSON.stringify(doc.data.attributes?.error ?? null)}`,
      {
        runId,
      },
    );
  }
  throw new CliError('FLOW_RUN_CANCELLED', `the run ${runId} was cancelled`, { runId });
}
