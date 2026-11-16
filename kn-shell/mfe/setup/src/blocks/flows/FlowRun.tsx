// `kn.flow-run` (kn-dev spec p3/13 C16, D4): one run. The header names the flow and version, the
// status, who it ran as and when; the canvas is the version the run pinned
// (`GET /api/flows/{id}/_history/{flowVersion}`), read-only, each state with its latest step status;
// the steps table lists every attempt in order and opens one's snapshots. Cancel while the run is
// not final, Retry once it failed or was cancelled. While the run is not final, the run and its
// steps are read again every `pollSeconds`.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import {
  Badge,
  Button,
  ErrorMessage,
  Menu,
  Page,
  PageHeader,
  Section,
  Skeleton,
  Table,
  TableCell,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useMemo, useState } from 'react';
import { FLOW_RUN_STEPS, FLOW_RUNS, FLOWS } from '../../api.ts';
import { routeOf, text } from '../pages/props.ts';
import { isObject, type JsonObject, machineAt } from './document.ts';
import { FlowCanvas } from './FlowCanvas.tsx';
import { positionsOf } from './layout.ts';
import { detailOf, duration, FINAL_RUN, objectOr, pretty, type Row, relatedId, statusOf, when } from './model.ts';

interface Run {
  readonly flowName?: string | null;
  readonly flowVersion?: number | null;
  readonly status?: string | null;
  readonly test?: boolean | null;
  readonly trigger?: unknown;
  readonly input?: unknown;
  readonly output?: unknown;
  readonly error?: unknown;
  readonly actor?: string | null;
  readonly actorSource?: string | null;
  readonly queuedAt?: string | null;
  readonly startedAt?: string | null;
  readonly finishedAt?: string | null;
  readonly stepCount?: number | null;
  readonly mode?: string | null;
}

interface Step {
  readonly sequence?: number | null;
  readonly stateName?: string | null;
  readonly stateType?: string | null;
  readonly tool?: string | null;
  readonly status?: string | null;
  readonly attempt?: number | null;
  readonly caught?: boolean | null;
  readonly retrying?: boolean | null;
  readonly input?: unknown;
  readonly output?: unknown;
  readonly truncated?: boolean | null;
  readonly error?: unknown;
  readonly durationMs?: number | null;
}

const CANCELLABLE = new Set(['QUEUED', 'RUNNING', 'WAITING']);
const RETRYABLE = new Set(['FAILED', 'CANCELLED']);
const STEP_PAGE = '200';

/** Each state's latest step status (C16): the step with the highest sequence wins. */
export function latestStatuses(steps: readonly Row<Step>[]): ReadonlyMap<string, string> {
  const latest = new Map<string, { sequence: number; status: string }>();
  for (const step of steps) {
    const name = step.attributes.stateName;
    if (typeof name !== 'string') continue;
    const sequence = step.attributes.sequence ?? 0;
    const status =
      step.attributes.caught === true
        ? 'CAUGHT'
        : step.attributes.retrying === true
          ? 'RETRYING'
          : String(step.attributes.status ?? '');
    const seen = latest.get(name);
    if (seen === undefined || sequence >= seen.sequence) latest.set(name, { sequence, status });
  }
  return new Map([...latest].map(([name, { status }]) => [name, status]));
}

function Snapshot({
  testId,
  label,
  value,
}: {
  readonly testId: string;
  readonly label: string;
  readonly value: unknown;
}): ReactNode {
  return (
    <div className="grid gap-1" data-testid={testId}>
      <p className="font-medium text-sm">{label}</p>
      <pre className="max-h-64 overflow-auto rounded-md bg-muted p-2 font-mono text-xs">{pretty(value ?? null)}</pre>
    </div>
  );
}

export interface FlowRunViewProps {
  readonly runId: string;
  readonly flowRoute: string | undefined;
  readonly runRoute: string | undefined;
  readonly pollSeconds: number;
}

export function FlowRunView({ runId, flowRoute, runRoute, pollSeconds }: FlowRunViewProps): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [picked, setPicked] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<string | null>(null);
  const interval = pollSeconds * 1000;
  const run = useQuery({
    queryKey: ['flow-run', runId],
    queryFn: async ({ signal }) => {
      const answer = await api.get<{ readonly data: Row<Run> }>(`/api/${FLOW_RUNS}/${encodeURIComponent(runId)}`, {
        signal,
      });
      return { row: answer.data.data, etag: answer.etag };
    },
    refetchInterval: (query) => {
      const status = query.state.data?.row.attributes.status;
      return typeof status === 'string' && FINAL_RUN.has(status) ? false : interval;
    },
  });
  const status = String(run.data?.row.attributes.status ?? '');
  const final = FINAL_RUN.has(status);
  // `final` is in the keys of the steps and child runs: the run turning final reads them once more,
  // since the last poll may have run before the last step was written. The rows stay on screen.
  const steps = useQuery<readonly Row<Step>[]>({
    queryKey: ['flow-run', runId, 'steps', final],
    placeholderData: (previous) => previous,
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: readonly Row<Step>[] }>(`/api/${FLOW_RUN_STEPS}`, {
          signal,
          query: { 'filter[run]': runId, sort: 'sequence', 'page[size]': STEP_PAGE },
        })
      ).data.data,
    enabled: run.data !== undefined,
    refetchInterval: final ? false : interval,
  });
  const flowId = run.data === undefined ? null : relatedId(run.data.row, 'flow');
  const version = run.data?.row.attributes.flowVersion ?? null;
  const pinned = useQuery({
    queryKey: ['flow-run', runId, 'version', flowId, version],
    enabled: run.data !== undefined,
    retry: false,
    queryFn: async ({ signal }): Promise<JsonObject | null> => {
      if (flowId === null || version === null) return null;
      try {
        const answer = await api.get<{ readonly data: Row<{ readonly snapshot?: unknown }> }>(
          `/api/${FLOWS}/${encodeURIComponent(flowId)}/_history/${version}`,
          { signal },
        );
        const snapshot = answer.data.data.attributes.snapshot;
        return isObject(snapshot) ? snapshot : null;
      } catch (error) {
        if (statusOf(error) === 404 || statusOf(error) === 403) return null;
        throw error;
      }
    },
  });
  const children = useQuery<readonly Row<Run>[]>({
    queryKey: ['flow-run', runId, 'children', final],
    placeholderData: (previous) => previous,
    enabled: run.data !== undefined,
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: readonly Row<Run>[] }>(`/api/${FLOW_RUNS}`, {
          signal,
          query: { 'filter[parentRun]': runId, sort: 'queuedAt', 'page[size]': '50' },
        })
      ).data.data,
    refetchInterval: final ? false : interval,
  });
  const statuses = useMemo(() => latestStatuses(steps.data ?? []), [steps.data]);
  const definition = pinned.data === null || pinned.data === undefined ? null : pinned.data.definition;
  const machine = useMemo(() => (isObject(definition) ? machineAt(definition, []) : null), [definition]);
  const positions = useMemo(() => positionsOf(pinned.data?.layout ?? null), [pinned.data]);
  if (run.isPending) return <Skeleton />;
  if (run.isError || run.data === undefined) {
    return <ErrorMessage title={t('core.flows.runError')} onRetry={() => void run.refetch()} />;
  }
  const attributes = run.data.row.attributes;
  const trigger = objectOr(attributes.trigger);
  const error = objectOr(attributes.error);
  const open = (id: string) => {
    if (runRoute !== undefined) navigation.navigate(runRoute, { id });
  };
  const cancel = async () => {
    setBusy(true);
    setRefusal(null);
    try {
      await api.patch(
        `/api/${FLOW_RUNS}/${encodeURIComponent(runId)}`,
        { data: { type: FLOW_RUNS, id: runId, attributes: { status: 'CANCELLED' } } },
        run.data?.etag === null || run.data?.etag === undefined ? {} : { ifMatch: run.data.etag },
      );
      await run.refetch();
    } catch (failure) {
      setRefusal(detailOf(failure));
    } finally {
      setBusy(false);
    }
  };
  const retry = async (mode: 'full' | 'from-failure') => {
    setBusy(true);
    setRefusal(null);
    try {
      const answer = await api.post<{ readonly data: Row }>(`/api/${FLOW_RUNS}`, {
        data: {
          type: FLOW_RUNS,
          attributes: { mode },
          relationships: { retryOf: { data: { type: FLOW_RUNS, id: runId } } },
        },
      });
      open(answer.data.data.id);
    } catch (failure) {
      setRefusal(detailOf(failure));
    } finally {
      setBusy(false);
    }
  };
  const link = (id: string | null, label: string) =>
    id === null || runRoute === undefined || !navigation.has(runRoute) ? null : (
      <a className="underline" href={navigation.href(runRoute, { id })}>
        {label}
      </a>
    );
  const pickedStep = (steps.data ?? []).find((step) => step.id === picked);
  const longest = Math.max(1, ...(steps.data ?? []).map((step) => step.attributes.durationMs ?? 0));
  return (
    <Page>
      <div className="grid gap-4" data-testid="flow-run" data-status={status} data-run={runId}>
        <PageHeader
          title={t('core.flows.runTitle', { flow: attributes.flowName ?? '', version: version ?? '' })}
          actions={
            <div className="flex flex-wrap gap-2">
              {CANCELLABLE.has(status) ? (
                <Button
                  type="button"
                  variant="danger"
                  disabled={busy}
                  testId="flow-run-cancel"
                  onClick={() => void cancel()}
                >
                  {t('core.flows.cancelRun')}
                </Button>
              ) : null}
              {RETRYABLE.has(status) ? (
                <Menu
                  trigger={
                    <Button type="button" disabled={busy} testId="flow-run-retry">
                      {t('core.flows.retryRun')}
                    </Button>
                  }
                  items={[
                    {
                      key: 'full',
                      label: t('core.flows.retryFull'),
                      testId: 'flow-run-retry-full',
                      onSelect: () => void retry('full'),
                    },
                    {
                      key: 'from-failure',
                      label: t('core.flows.retryFromFailure'),
                      testId: 'flow-run-retry-from-failure',
                      onSelect: () => void retry('from-failure'),
                    },
                  ]}
                />
              ) : null}
            </div>
          }
        />
        {refusal === null ? null : (
          <p role="alert" className="text-danger text-sm" data-testid="flow-run-refusal">
            {refusal}
          </p>
        )}
        <dl className="grid grid-cols-[max-content_1fr] gap-x-4 gap-y-1 text-sm">
          <dt>{t('core.flows.runFlow')}</dt>
          <dd>
            {flowId !== null && flowRoute !== undefined && navigation.has(flowRoute) ? (
              <a className="underline" href={navigation.href(flowRoute, { id: flowId })}>
                {attributes.flowName ?? flowId}
              </a>
            ) : (
              (attributes.flowName ?? '')
            )}
          </dd>
          <dt>{t('core.flows.runStatus')}</dt>
          <dd className="flex gap-2">
            <Badge>{status}</Badge>
            {attributes.test === true ? <Badge>{t('core.flows.testMarker')}</Badge> : null}
          </dd>
          <dt>{t('core.flows.runTrigger')}</dt>
          <dd>{typeof trigger.type === 'string' ? trigger.type : ''}</dd>
          <dt>{t('core.flows.runActor')}</dt>
          <dd>
            {[attributes.actor, attributes.actorSource]
              .filter((part) => typeof part === 'string' && part !== '')
              .join(' · ')}
          </dd>
          <dt>{t('core.flows.runTimes')}</dt>
          <dd>
            {t('core.flows.runTimesValue', {
              queued: when(attributes.queuedAt),
              started: when(attributes.startedAt),
              finished: when(attributes.finishedAt),
            })}
          </dd>
          {attributes.startedAt && attributes.finishedAt ? (
            <>
              <dt>{t('core.flows.runDuration')}</dt>
              <dd>{duration(Date.parse(attributes.finishedAt) - Date.parse(attributes.startedAt))}</dd>
            </>
          ) : null}
          {typeof error.name === 'string' ? (
            <>
              <dt>{t('core.flows.runErrorName')}</dt>
              <dd>
                {[error.name, typeof error.cause === 'string' ? error.cause : '']
                  .filter((part) => part !== '')
                  .join(': ')}
              </dd>
            </>
          ) : null}
        </dl>
        <div className="flex flex-wrap gap-3 text-sm">
          {link(relatedId(run.data.row, 'parentRun'), t('core.flows.parentRun'))}
          {link(relatedId(run.data.row, 'retryOf'), t('core.flows.retriedRun'))}
          {relatedId(run.data.row, 'jobRun') === null ? null : (
            <span>{t('core.flows.fromJobRun', { id: relatedId(run.data.row, 'jobRun') ?? '' })}</span>
          )}
        </div>
        {pinned.isPending ? <Skeleton /> : null}
        {!pinned.isPending && machine === null ? (
          <p
            className="rounded-md border border-border p-3 text-muted-fg text-sm"
            data-testid="flow-run-version-missing"
          >
            {t('core.flows.versionMissing')}
          </p>
        ) : null}
        {machine === null ? null : (
          <FlowCanvas
            machine={machine}
            path={[]}
            positions={positions}
            statuses={statuses}
            readOnly
            testId="flow-run-canvas"
          />
        )}
        {(children.data ?? []).length === 0 ? null : (
          <Section title={t('core.flows.childRuns')}>
            <ul className="grid gap-1 text-sm">
              {(children.data ?? []).map((child) => (
                <li key={child.id}>
                  {link(
                    child.id,
                    t('core.flows.childRun', {
                      flow: child.attributes.flowName ?? '',
                      status: child.attributes.status ?? '',
                    }),
                  )}
                </li>
              ))}
            </ul>
          </Section>
        )}
        <Section title={t('core.flows.steps')}>
          <div data-testid="flow-run-steps">
            <Table>
              <thead>
                <TableRow>
                  <TableHeaderCell>{t('core.flows.stepSequence')}</TableHeaderCell>
                  <TableHeaderCell>{t('core.flows.stepState')}</TableHeaderCell>
                  <TableHeaderCell>{t('core.flows.stepType')}</TableHeaderCell>
                  <TableHeaderCell>{t('core.flows.stepTool')}</TableHeaderCell>
                  <TableHeaderCell>{t('core.flows.stepStatus')}</TableHeaderCell>
                  <TableHeaderCell>{t('core.flows.stepAttempt')}</TableHeaderCell>
                  <TableHeaderCell>{t('core.flows.stepDuration')}</TableHeaderCell>
                </TableRow>
              </thead>
              <tbody>
                {(steps.data ?? []).map((step) => {
                  const ms = step.attributes.durationMs ?? 0;
                  return (
                    <TableRow
                      key={step.id}
                      data-testid="flow-run-step"
                      data-state={step.attributes.stateName ?? ''}
                      data-attempt={step.attributes.attempt ?? 1}
                      data-status={step.attributes.status ?? ''}
                      tabIndex={0}
                      aria-selected={picked === step.id}
                      className="cursor-pointer"
                      onClick={() => setPicked(step.id)}
                      onKeyDown={(event) => {
                        if (event.key === 'Enter' || event.key === ' ') {
                          event.preventDefault();
                          setPicked(step.id);
                        }
                      }}
                    >
                      <TableCell>{step.attributes.sequence ?? ''}</TableCell>
                      <TableCell>{step.attributes.stateName ?? ''}</TableCell>
                      <TableCell>{step.attributes.stateType ?? ''}</TableCell>
                      <TableCell>{step.attributes.tool ?? ''}</TableCell>
                      <TableCell>
                        {[
                          step.attributes.status ?? '',
                          step.attributes.caught === true ? t('core.flows.caught') : '',
                          step.attributes.retrying === true ? t('core.flows.retrying') : '',
                        ]
                          .filter((part) => part !== '')
                          .join(' · ')}
                      </TableCell>
                      <TableCell>{step.attributes.attempt ?? 1}</TableCell>
                      <TableCell>
                        <div className="flex items-center gap-2">
                          <div
                            className="h-2 rounded bg-primary"
                            style={{ width: `${Math.max(2, (ms / longest) * 120)}px` }}
                          />
                          <span>{duration(step.attributes.durationMs)}</span>
                        </div>
                      </TableCell>
                    </TableRow>
                  );
                })}
              </tbody>
            </Table>
          </div>
        </Section>
        {pickedStep === undefined ? null : (
          <Section
            title={t('core.flows.stepDetail', {
              state: pickedStep.attributes.stateName ?? '',
              attempt: pickedStep.attributes.attempt ?? 1,
            })}
          >
            <div className="grid gap-3">
              {pickedStep.attributes.truncated === true ? (
                <p className="text-warning text-sm">{t('core.flows.truncated')}</p>
              ) : null}
              <Snapshot
                testId="flow-run-step-input"
                label={t('core.flows.stepInput')}
                value={pickedStep.attributes.input}
              />
              <Snapshot
                testId="flow-run-step-output"
                label={t('core.flows.stepOutput')}
                value={pickedStep.attributes.output}
              />
              {pickedStep.attributes.error === null || pickedStep.attributes.error === undefined ? null : (
                <Snapshot
                  testId="flow-run-step-error"
                  label={t('core.flows.stepError')}
                  value={pickedStep.attributes.error}
                />
              )}
            </div>
          </Section>
        )}
      </div>
    </Page>
  );
}

export function FlowRun({ props }: ViewComponentProps): ReactNode {
  const runId = text(props.run);
  if (runId === null) return null;
  const poll = typeof props.pollSeconds === 'number' && Number.isInteger(props.pollSeconds) ? props.pollSeconds : 2;
  return (
    <FlowRunView
      runId={runId}
      flowRoute={routeOf(props.flowRoute)}
      runRoute={routeOf(props.runRoute)}
      pollSeconds={Math.min(60, Math.max(1, poll))}
    />
  );
}
