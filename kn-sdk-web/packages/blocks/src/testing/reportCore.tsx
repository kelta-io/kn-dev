/**
 * The report builder over the shared core, as the shell runs it (kn-dev spec p11/04): the catalog, and a
 * host whose only answers are a report's figures. For the builder's tests and stories.
 */
import { CoreRuntime, type Host, loadUiCore } from '@kn/ui-core';
import { type ReactNode, useEffect, useState } from 'react';
import type { Report } from '../report-builder/types.ts';
import compiled from '../view-runtime/compiled.json' with { type: 'json' };
import { CoreRuntimeContext } from '../view-runtime/runtime.ts';
import { resultOf } from './reportBuilder.ts';
import { RESULT } from './reportSchedule.ts';

/** What the saved report was run with, each time. */
export const askedRuns: unknown[] = [];

const answer = (status: number, body: unknown) => ({ status, headers: {}, body });

/** Every data set's figures, as `report-previews` answers them. */
function figures(definition: Report): unknown {
  const [first, ...others] = definition.datasets.map(({ key }) => resultOf(definition, key));
  return { ...first, datasets: [first, ...others].flatMap((one) => one?.datasets ?? []) };
}

const host = {
  http: async ({ method, path, body }: { method: string; path: string; body?: unknown }) => {
    if (method === 'POST' && path === '/api/report-previews') {
      const { definition } = (body as { data: { attributes: { definition: Report } } }).data.attributes;
      return answer(200, {
        data: { type: 'report-previews', id: '0190a0c0-0000-7000-8000-0000000000f1', attributes: figures(definition) },
      });
    }
    if (method === 'POST' && path === '/api/report-runs') {
      // The page of a schedule's picture runs its saved report.
      askedRuns.push((body as { data: { attributes: { parameters?: unknown } } }).data.attributes.parameters);
      return answer(200, {
        data: { type: 'report-runs', id: 'run_1', attributes: { status: 'completed', mode: 'live' } },
        included: [{ type: 'report-results', id: 'run_1', attributes: RESULT }],
      });
    }
    return answer(404, { errors: [{ status: '404', code: 'NOT_FOUND', title: 'Not found' }] });
  },
  navigate: () => undefined,
  openExternal: () => undefined,
  toast: () => undefined,
  confirm: async () => true,
  realtimeSend: () => undefined,
  signedOut: () => undefined,
} as unknown as Host;

/** `bytes` is the WASM itself, for a test; a story fetches the package's. */
export async function reportCore(bytes?: Uint8Array): Promise<CoreRuntime> {
  const core = await loadUiCore(
    compiled as unknown as Parameters<typeof loadUiCore>[0],
    {},
    {
      now: '2026-12-31T10:00:00Z',
      timeZone: 'UTC',
      locale: 'en',
      weekStart: 1,
      renderer: 'web',
      capabilities: [],
      slug: 'acme',
    },
    bytes,
  );
  return new CoreRuntime({ core, host });
}

let loading: Promise<CoreRuntime> | undefined;
let loaded: CoreRuntime | undefined;

/** The one runtime of the stories; a test gives the WASM's bytes before it draws one. */
export function loadReportCore(bytes?: Uint8Array): Promise<CoreRuntime> {
  loading ??= reportCore(bytes).then((runtime) => {
    loaded = runtime;
    return runtime;
  });
  return loading;
}

export function ReportCore({
  runtime,
  children,
}: {
  readonly runtime?: CoreRuntime;
  readonly children: ReactNode;
}): ReactNode {
  const [core, setCore] = useState(runtime ?? loaded ?? null);
  useEffect(() => {
    if (core === null) void loadReportCore().then(setCore);
  }, [core]);
  return core === null ? null : <CoreRuntimeContext.Provider value={core}>{children}</CoreRuntimeContext.Provider>;
}
