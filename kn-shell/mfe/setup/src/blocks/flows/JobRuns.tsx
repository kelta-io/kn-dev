// `kn.job-runs` (kn-dev spec p3/13 C18): one scheduled job's runs, newest first, read again every
// `pollSeconds` while one is not final, with Run now (`POST /api/job-runs`, spec p3/01 C8). A
// `flow.run` run links its flow run through the job's output (`flowRun`).
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import {
  Badge,
  Button,
  EmptyState,
  ErrorMessage,
  Section,
  Skeleton,
  Table,
  TableCell,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { JOB_RUNS, SCHEDULED_JOBS } from '../../api.ts';
import { routeOf, text } from '../pages/props.ts';
import { detailOf, FINAL_JOB_RUN, objectOr, type Row, when } from './model.ts';

interface JobRun {
  readonly status?: string | null;
  readonly trigger?: string | null;
  readonly queuedAt?: string | null;
  readonly startedAt?: string | null;
  readonly finishedAt?: string | null;
  readonly errorCode?: string | null;
  readonly errorDetail?: string | null;
  readonly reason?: string | null;
  readonly output?: unknown;
}

export interface JobRunsProps {
  readonly scheduledJob: string;
  readonly runNow?: boolean;
  readonly pageSize?: number;
  readonly pollSeconds?: number;
  readonly flowRunRoute?: string | undefined;
  readonly title?: string | undefined;
}

const integerOr = (value: unknown, fallback: number, min: number, max: number): number =>
  typeof value === 'number' && Number.isInteger(value) ? Math.min(max, Math.max(min, value)) : fallback;

export function JobRunList({
  scheduledJob,
  runNow = true,
  pageSize = 10,
  pollSeconds = 2,
  flowRunRoute,
  title,
}: JobRunsProps): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const runs = useQuery({
    queryKey: ['job-runs', scheduledJob, pageSize],
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: readonly Row<JobRun>[] }>(`/api/${JOB_RUNS}`, {
          signal,
          query: {
            'filter[scheduledJob]': scheduledJob,
            sort: '-queuedAt',
            'page[size]': String(pageSize),
          },
        })
      ).data.data,
    refetchInterval: (query) =>
      (query.state.data ?? []).some((run) => !FINAL_JOB_RUN.has(String(run.attributes.status ?? '')))
        ? pollSeconds * 1000
        : false,
  });
  const start = async () => {
    setBusy(true);
    setRefusal(null);
    try {
      await api.post(`/api/${JOB_RUNS}`, {
        data: {
          type: JOB_RUNS,
          attributes: {},
          relationships: { scheduledJob: { data: { type: SCHEDULED_JOBS, id: scheduledJob } } },
        },
      });
      await runs.refetch();
    } catch (error) {
      setRefusal(detailOf(error));
    } finally {
      setBusy(false);
    }
  };
  return (
    <Section title={title ?? t('core.jobs.runs')}>
      <div className="grid gap-2" data-testid="job-runs">
        {runNow ? (
          <div>
            <Button type="button" size="sm" disabled={busy} testId="job-runs-run-now" onClick={() => void start()}>
              {t('core.jobs.runNow')}
            </Button>
          </div>
        ) : null}
        {refusal === null ? null : (
          <p role="alert" className="text-danger text-sm" data-testid="job-runs-error">
            {refusal}
          </p>
        )}
        {runs.isPending ? <Skeleton /> : null}
        {runs.isError ? <ErrorMessage title={t('core.jobs.runsError')} onRetry={() => void runs.refetch()} /> : null}
        {runs.data !== undefined && runs.data.length === 0 ? <EmptyState title={t('core.jobs.noRuns')} /> : null}
        {runs.data !== undefined && runs.data.length > 0 ? (
          <Table>
            <thead>
              <TableRow>
                <TableHeaderCell>{t('core.jobs.status')}</TableHeaderCell>
                <TableHeaderCell>{t('core.jobs.trigger')}</TableHeaderCell>
                <TableHeaderCell>{t('core.jobs.queuedAt')}</TableHeaderCell>
                <TableHeaderCell>{t('core.jobs.startedAt')}</TableHeaderCell>
                <TableHeaderCell>{t('core.jobs.finishedAt')}</TableHeaderCell>
                <TableHeaderCell>{t('core.jobs.error')}</TableHeaderCell>
              </TableRow>
            </thead>
            <tbody>
              {runs.data.map((run) => {
                const flowRun = text(objectOr(run.attributes.output).flowRun);
                const status = String(run.attributes.status ?? '');
                return (
                  <TableRow key={run.id} data-testid="job-run" data-status={status}>
                    <TableCell>
                      <Badge>{status}</Badge>
                      {flowRun !== null && flowRunRoute !== undefined && navigation.has(flowRunRoute) ? (
                        <a className="ml-2 text-sm underline" href={navigation.href(flowRunRoute, { id: flowRun })}>
                          {t('core.jobs.openFlowRun')}
                        </a>
                      ) : null}
                    </TableCell>
                    <TableCell>{run.attributes.trigger ?? ''}</TableCell>
                    <TableCell>{when(run.attributes.queuedAt)}</TableCell>
                    <TableCell>{when(run.attributes.startedAt)}</TableCell>
                    <TableCell>{when(run.attributes.finishedAt)}</TableCell>
                    <TableCell>
                      {[run.attributes.errorCode, run.attributes.errorDetail ?? run.attributes.reason]
                        .filter((part) => part !== null && part !== undefined && part !== '')
                        .join(': ')}
                    </TableCell>
                  </TableRow>
                );
              })}
            </tbody>
          </Table>
        ) : null}
      </div>
    </Section>
  );
}

/** The block: its props as the view gives them. */
export function JobRuns({ props }: ViewComponentProps): ReactNode {
  const scheduledJob = text(props.scheduledJob);
  if (scheduledJob === null) return null;
  return (
    <JobRunList
      scheduledJob={scheduledJob}
      runNow={props.runNow !== false}
      pageSize={integerOr(props.pageSize, 10, 1, 100)}
      pollSeconds={integerOr(props.pollSeconds, 2, 1, 60)}
      flowRunRoute={routeOf(props.flowRunRoute)}
    />
  );
}
