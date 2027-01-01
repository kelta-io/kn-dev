/** The open data set's figures, live (kn-dev spec p11/04 R18, R19), and what is wrong with it. */
import { Button, cn, Icon, Skeleton, useLocale } from '@kn/ui';
import { type ReactNode, useMemo, useRef } from 'react';
import { CoreView } from '../view-runtime/CoreView.tsx';
import { ReportHeadContext } from '../view-runtime/runtime.ts';
import { useBuilder, useBuilderT } from './context.tsx';
import { ordered } from './problems.ts';
import type { Figures } from './run.ts';
import type { Fix, Problem } from './types.ts';

/** The page of a run cut to one table: what the reader's page would draw of it. */
export function tableOf({ dataset, checked, result, definition }: Figures): object {
  const page = (checked.page ?? {}) as Readonly<Record<string, unknown>> & { datasets?: readonly { key: string }[] };
  const automatic = (checked.blocks?.[dataset] ?? []) as readonly { type?: string; props?: object }[];
  const list = automatic.find(({ type }) => type === 'kn.data-table');
  const node =
    checked.datasets.find(({ key }) => key === dataset)?.kind === 'records' && list !== undefined
      ? { ...list, props: { ...list.props, source: 'd0' } }
      : {
          type: 'kn.pivot',
          componentVersion: '1.0.0',
          props: { source: 'd0' },
        };
  return {
    page: {
      ...page,
      title: '',
      description: null,
      summary: undefined,
      actions: [],
      parameters: [],
      datasets: (page.datasets ?? []).filter(({ key }) => key === dataset).map((one) => ({ ...one, source: 'd0' })),
      layout: {
        schemaVersion: 1,
        state: {},
        actions: {},
        sources: { d0: { kind: 'report', dataset } },
        nodes: [{ kind: 'component', slots: {}, events: {}, ...node, id: 'result' }],
      },
    },
    result,
    definition,
  };
}

/** What the server said went wrong, when it said so in words. */
export function wordsOfFailure(failure: unknown): string | undefined {
  const { detail } = (failure ?? {}) as { detail?: unknown };
  return typeof detail === 'string' && detail !== '' ? detail : undefined;
}

export function Result(): ReactNode {
  const t = useBuilderT();
  const locale = useLocale();
  const store = useBuilder();
  const { runs } = store.state;
  const { dataset } = store;
  const figures = runs.figures?.dataset === dataset?.key ? runs.figures : null;
  // Each run opens a session of its own; the last good one stays until there is another.
  const seen = useRef<{ readonly of: Figures | null; readonly n: number }>({ of: null, n: 0 });
  if (seen.current.of !== figures) seen.current = { of: figures, n: seen.current.n + 1 };
  const target = useMemo(() => (figures === null ? null : { reportPage: { given: tableOf(figures) } }), [figures]);
  const busy = runs.checking || runs.running;
  const waits = figures === null && !busy && !runs.manual && runs.failure === null;
  return (
    <section
      data-testid="kn-report-builder-result"
      data-current={runs.current}
      aria-label={t('blocks.reportBuilder.result.title')}
      aria-busy={busy}
      className="flex min-w-0 flex-col gap-2"
    >
      <div className="flex min-h-8 items-center gap-3">
        <h2 className="m-0 font-semibold text-sm">{t('blocks.reportBuilder.result.title')}</h2>
        <span data-testid="kn-report-builder-took" className="text-muted-fg text-xs">
          {busy
            ? t('blocks.reportBuilder.result.running')
            : figures === null || !runs.current
              ? ''
              : t('blocks.reportBuilder.result.took', {
                  seconds: new Intl.NumberFormat(locale, { maximumFractionDigits: 1 }).format(
                    Math.max(0.1, figures.tookMs / 1000),
                  ),
                })}
        </span>
        {runs.manual ? (
          <Button
            size="sm"
            variant="secondary"
            className="ml-auto"
            testId="kn-report-builder-run"
            disabled={runs.running || runs.current}
            onClick={() => store.runNow()}
          >
            <Icon name="play" />
            {t('blocks.reportBuilder.result.run')}
          </Button>
        ) : null}
      </div>
      {runs.manual && !runs.current ? (
        <p className="m-0 text-muted-fg text-sm">{t('blocks.reportBuilder.result.slow')}</p>
      ) : null}
      <Problems />
      {runs.failure === null ? null : (
        <p role="alert" className="m-0 text-danger text-sm">
          {wordsOfFailure(runs.failure) ?? t('blocks.reportBuilder.result.failed')}
        </p>
      )}
      {target === null ? (
        waits || busy ? (
          <Skeleton className="h-40 w-full" />
        ) : null
      ) : (
        <div className={cn('min-w-0 overflow-x-auto', !runs.current && 'opacity-50')}>
          <ReportHeadContext.Provider value={null}>
            <CoreView key={seen.current.n} target={target as never} options={{ page: true }} />
          </ReportHeadContext.Provider>
        </div>
      )}
    </section>
  );
}

const TONE: Readonly<Record<Problem['severity'], string>> = {
  error: 'border-danger',
  warning: 'border-border',
  notice: 'border-border',
};

/** Everything the checker says, with the ways out it offers (R19). */
export function Problems(): ReactNode {
  const t = useBuilderT();
  const store = useBuilder();
  const problems = ordered(store.checked?.problems ?? []);
  // The check says what would help if the run stopped; whether it did is the run's own answer.
  const { figures, current } = store.state.runs;
  const ended = figures?.result.datasets.find(({ key }) => key === store.dataset?.key)?.status;
  const stops = (store.checked?.stops ?? []).filter(
    ({ dataset, status }) => current && dataset === store.dataset?.key && status === ended,
  );
  if (problems.length === 0 && stops.length === 0) return null;
  const fixes = (list: readonly Fix[]): ReactNode =>
    list.map((fix) => (
      <Button
        key={fix.label}
        size="sm"
        variant="secondary"
        testId="kn-report-builder-fix"
        onClick={() => store.repair(fix)}
      >
        {fix.label}
      </Button>
    ));
  return (
    <ul
      data-testid="kn-report-builder-problems"
      aria-label={t('blocks.reportBuilder.problems.title')}
      className="m-0 flex list-none flex-col gap-2 p-0"
    >
      {problems.map((problem) => (
        <li
          key={`${problem.pointer}:${problem.code}`}
          data-severity={problem.severity}
          className={cn(
            'flex flex-wrap items-center gap-2 rounded-md border px-3 py-2 text-sm',
            TONE[problem.severity],
          )}
        >
          <span className="min-w-0 flex-1">
            <span className={cn('font-medium', problem.severity === 'error' && 'text-danger')}>
              {t(`blocks.reportBuilder.problems.${problem.severity}`)}
            </span>{' '}
            {problem.detail}
            {problem.hint === undefined ? null : <span className="text-muted-fg"> {problem.hint}</span>}
          </span>
          {fixes(problem.fixes ?? [])}
          <Button size="sm" variant="ghost" onClick={() => store.reveal(problem.pointer)}>
            {t('blocks.reportBuilder.problems.show')}
          </Button>
        </li>
      ))}
      {stops.map((stop) => (
        <li
          key={stop.status}
          className="flex flex-wrap items-center gap-2 rounded-md border border-border px-3 py-2 text-sm"
        >
          <span className="min-w-0 flex-1">{t(`blocks.reportBuilder.stops.${stop.status}`)}</span>
          {fixes(stop.fixes)}
        </li>
      ))}
    </ul>
  );
}
