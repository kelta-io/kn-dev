/** "Runs and deliveries" of one schedule (kn-dev spec p11/06 R13, R14, R29): what was sent, and to whom. */
import {
  AlertDialog,
  Badge,
  type BadgeProps,
  Button,
  EmptyState,
  Icon,
  PageHeader,
  Skeleton,
  toast,
  useLocale,
} from '@kn/ui';
import { useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { RouteLink, useBlocks } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import {
  EDIT,
  Failed,
  Gone,
  LIBRARY,
  REPORT,
  State,
  saidOf,
  useAsked,
  useMoment,
  usePort,
  useScheduleT,
} from './context.tsx';
import { cronWords } from './cron.ts';
import { isGone, type SchedulePort } from './port.ts';
import type { Delivery, Run, Schedule } from './types.ts';

/** How often a run that is still going is looked at again. */
const AGAIN_MS = 3000;
const sentence = (text: string): string => text.charAt(0).toLocaleUpperCase() + text.slice(1);

export function ReportScheduleRunsNode({ props }: ViewComponentProps): ReactNode {
  const { schedule } = props;
  return typeof schedule === 'string' && schedule !== '' ? <ReportScheduleRuns schedule={schedule} /> : <Gone />;
}

export function ReportScheduleRuns({
  schedule: id,
  port: given,
}: {
  readonly schedule: string;
  readonly port?: SchedulePort | undefined;
}): ReactNode {
  const t = useScheduleT();
  const locale = useLocale();
  const port = usePort(given);
  const client = useQueryClient();
  const { navigation } = useBlocks();
  const [busy, setBusy] = useState(false);
  const [deleting, setDeleting] = useState(false);
  const asked = useAsked(deleting);
  const [failure, setFailure] = useState<string | null>(null);
  const schedule = useQuery({
    queryKey: ['report-schedules', 'one', id],
    queryFn: ({ signal }) => port.schedule(id, signal),
    retry: false,
  });
  const moment = useMoment(schedule.data?.attributes.timeZone);
  if (schedule.isPending) return <Skeleton className="h-96 w-full" testId="kn-report-schedule-runs-loading" />;
  if (schedule.isError) {
    return isGone(schedule.error) ? <Gone /> : <Failed onRetry={() => void schedule.refetch()} />;
  }
  const { attributes, relationships } = schedule.data;
  const doing = async (what: () => Promise<unknown>, said: string | null): Promise<boolean> => {
    setBusy(true);
    setFailure(null);
    try {
      await what();
      await client.invalidateQueries({ queryKey: ['report-schedules'] });
      if (said !== null) toast(said, 'success');
      return true;
    } catch (error) {
      setFailure(saidOf(error, t));
      return false;
    } finally {
      setBusy(false);
    }
  };
  const turn = (active: boolean): void => void doing(() => port.update(id, { active }), null);
  const { active, pausedReason } = attributes;
  const resume = active || pausedReason === 'stoppedByAdmin' ? null : pausedReason === 'copyChanged' ? 'look' : 'start';
  return (
    <div data-testid="kn-report-schedule-runs" className="flex min-w-0 flex-col gap-5">
      <PageHeader
        title={attributes.name ?? attributes.reportTitle}
        badge={<State of={attributes} />}
        description={
          <span className="flex flex-col gap-1">
            <RouteLink route={REPORT} params={{ id: relationships.report.data.id }}>
              {attributes.reportTitle}
            </RouteLink>
            <span data-testid="kn-report-schedule-words">{sentence(cronWords(attributes.cron, t, locale))}</span>
            {attributes.nextRunAt !== null && active ? (
              <span>{t('blocks.reportSchedule.runs.next', { time: moment(attributes.nextRunAt) })}</span>
            ) : null}
            {!active && pausedReason !== null ? (
              <span data-testid="kn-report-schedule-paused">{t(`blocks.reportSchedule.paused.${pausedReason}`)}</span>
            ) : null}
          </span>
        }
        actions={
          <>
            {active ? (
              <Button variant="secondary" testId="kn-report-schedule-pause" disabled={busy} onClick={() => turn(false)}>
                {t('blocks.reportSchedule.runs.pause')}
              </Button>
            ) : resume === 'start' ? (
              <Button testId="kn-report-schedule-resume" disabled={busy} onClick={() => turn(true)}>
                {t('blocks.reportSchedule.runs.resume')}
              </Button>
            ) : resume === 'look' ? (
              <Button asChild testId="kn-report-schedule-look">
                <RouteLink route={EDIT} params={{ id }}>
                  {t('blocks.reportSchedule.runs.lookAgain')}
                </RouteLink>
              </Button>
            ) : null}
            {active ? (
              <Button
                variant="secondary"
                testId="kn-report-schedule-send-now"
                disabled={busy}
                onClick={() => void doing(() => port.sendNow(id), t('blocks.reportSchedule.runs.sending'))}
              >
                {t('blocks.reportSchedule.runs.sendNow')}
              </Button>
            ) : null}
            <Button asChild variant="secondary" testId="kn-report-schedule-edit">
              <RouteLink route={EDIT} params={{ id }}>
                {t('blocks.reportSchedule.runs.edit')}
              </RouteLink>
            </Button>
            <Button
              variant="secondary"
              testId="kn-report-schedule-delete"
              disabled={busy}
              onClick={({ currentTarget }) => {
                asked.current = currentTarget;
                setDeleting(true);
              }}
            >
              {t('blocks.reportSchedule.runs.delete')}
            </Button>
          </>
        }
      />
      {failure === null ? null : (
        <p role="alert" data-testid="kn-report-schedule-failure" className="m-0 text-danger text-sm">
          {failure}
        </p>
      )}
      <History port={port} schedule={schedule.data} moment={moment} />
      <AlertDialog
        open={deleting}
        onOpenChange={setDeleting}
        testId="kn-report-schedule-delete-dialog"
        title={t('blocks.reportSchedule.runs.deleteTitle')}
        description={t('blocks.reportSchedule.runs.deleteText')}
        confirmLabel={t('blocks.reportSchedule.runs.delete')}
        cancelLabel={t('blocks.reportSchedule.cancel')}
        confirmTestId="kn-report-schedule-delete-yes"
        tone="danger"
        onConfirm={() => {
          setDeleting(false);
          void (async () => {
            setBusy(true);
            try {
              await port.remove(id);
              toast(t('blocks.reportSchedule.runs.deleted'), 'success');
              navigation.navigate(LIBRARY);
            } catch (error) {
              setFailure(saidOf(error, t));
              setBusy(false);
            }
          })();
        }}
      />
    </div>
  );
}

const TONES: Readonly<Record<string, BadgeProps['tone']>> = {
  running: 'info',
  waiting: 'info',
  done: 'success',
  handled: 'success',
  sent: 'success',
  failed: 'danger',
};

function History({
  port,
  schedule,
  moment,
}: {
  readonly port: SchedulePort;
  readonly schedule: Schedule;
  readonly moment: (at: string) => string;
}): ReactNode {
  const t = useScheduleT();
  const [opened, setOpened] = useState<string | null>(null);
  const runs = useInfiniteQuery({
    queryKey: ['report-schedules', 'runs', schedule.id],
    queryFn: ({ pageParam, signal }) => port.runs(schedule.id, pageParam, signal),
    initialPageParam: 1,
    getNextPageParam: (last, _, page) => (last.more ? page + 1 : undefined),
    refetchInterval: ({ state }) =>
      state.data?.pages[0]?.rows.some(({ attributes }) => attributes.status === 'running') === true ? AGAIN_MS : false,
    retry: false,
  });
  if (runs.isPending) return <Skeleton className="h-48 w-full" />;
  if (runs.isError) return <Failed onRetry={() => void runs.refetch()} />;
  // A run that began between two pages is on both.
  const all = [...new Map(runs.data.pages.flatMap(({ rows }) => rows).map((run) => [run.id, run])).values()];
  if (all.length === 0) {
    return (
      <EmptyState
        testId="kn-report-schedule-no-runs"
        title={t('blocks.reportSchedule.runs.none')}
        description={t('blocks.reportSchedule.runs.noneHelp')}
      />
    );
  }
  return (
    <section aria-labelledby="kn-report-schedule-history" className="flex flex-col gap-3">
      <h2 id="kn-report-schedule-history" className="m-0 font-semibold text-base">
        {t('blocks.reportSchedule.runs.history')}
      </h2>
      <ol className="m-0 flex list-none flex-col gap-2 p-0">
        {all.map((run) => (
          <RunRow
            key={run.id}
            run={run}
            port={port}
            moment={moment}
            open={opened === run.id}
            onToggle={() => setOpened(opened === run.id ? null : run.id)}
          />
        ))}
      </ol>
      {runs.hasNextPage ? (
        <Button
          variant="secondary"
          className="self-start"
          testId="kn-report-schedule-more"
          disabled={runs.isFetchingNextPage}
          onClick={() => void runs.fetchNextPage()}
        >
          {t('blocks.reportSchedule.more')}
        </Button>
      ) : null}
    </section>
  );
}

function RunRow({
  run,
  port,
  moment,
  open,
  onToggle,
}: {
  readonly run: Run;
  readonly port: SchedulePort;
  readonly moment: (at: string) => string;
  readonly open: boolean;
  readonly onToggle: () => void;
}): ReactNode {
  const t = useScheduleT();
  const { slot, test, status, reason, recipients, conditional, createdAt } = run.attributes;
  const time = moment(slot ?? createdAt);
  const panel = `kn-report-schedule-run-${run.id}`;
  return (
    <li data-testid="kn-report-schedule-run" data-status={status} className="rounded-md border border-border">
      <button
        type="button"
        aria-expanded={open}
        aria-controls={open ? panel : undefined}
        className="flex w-full flex-wrap items-center gap-x-3 gap-y-1 px-3 py-2 text-left text-sm hover:bg-accent"
        onClick={onToggle}
      >
        <Icon name={open ? 'chevron-down' : 'chevron-right'} className="size-4 shrink-0 text-muted-fg" />
        <span className="font-medium">{time}</span>
        <Badge tone={TONES[status] ?? 'neutral'} label={t(`blocks.reportSchedule.runs.status.${status}`)} />
        {test ? (
          <Badge label={t('blocks.reportSchedule.runs.test')} />
        ) : slot === null ? (
          <Badge label={t('blocks.reportSchedule.runs.now')} />
        ) : null}
        <span className="text-muted-fg">
          {reason === null
            ? t(conditional === true ? 'blocks.reportSchedule.runs.checked' : 'blocks.reportSchedule.runs.for', {
                count: recipients,
              })
            : t(`blocks.reportSchedule.reason.${reason}`)}
        </span>
      </button>
      {open ? (
        <section
          id={panel}
          aria-label={t('blocks.reportSchedule.runs.open', { time })}
          className="border-border border-t px-3 py-2"
        >
          <Deliveries run={run} port={port} />
        </section>
      ) : null}
    </li>
  );
}

function Deliveries({ run, port }: { readonly run: Run; readonly port: SchedulePort }): ReactNode {
  const t = useScheduleT();
  const deliveries = useInfiniteQuery({
    queryKey: ['report-schedules', 'deliveries', run.id],
    queryFn: ({ pageParam, signal }) => port.deliveries(run.id, pageParam, signal),
    initialPageParam: 1,
    getNextPageParam: (last, _, page) => (last.more ? page + 1 : undefined),
    refetchInterval: run.attributes.status === 'running' ? AGAIN_MS : false,
    retry: false,
  });
  if (deliveries.isPending) return <Skeleton className="h-16 w-full" />;
  if (deliveries.isError) return <Failed onRetry={() => void deliveries.refetch()} />;
  const all = deliveries.data.pages.flatMap(({ rows }) => rows);
  if (all.length === 0) return <p className="m-0 text-muted-fg text-sm">{t('blocks.reportSchedule.runs.nobody')}</p>;
  return (
    <>
      <ul className="m-0 flex list-none flex-col divide-y divide-border p-0">
        {all.map((one) => (
          <DeliveryRow key={one.id} delivery={one} />
        ))}
      </ul>
      {deliveries.hasNextPage ? (
        <Button
          size="sm"
          variant="secondary"
          className="mt-2"
          disabled={deliveries.isFetchingNextPage}
          onClick={() => void deliveries.fetchNextPage()}
        >
          {t('blocks.reportSchedule.more')}
        </Button>
      ) : null}
    </>
  );
}

const CHANNELS = ['email', 'in-app', 'push', 'chat'];

function DeliveryRow({ delivery: { attributes } }: { readonly delivery: Delivery }): ReactNode {
  const t = useScheduleT();
  const { name, kind, status, reason, refused, channels } = attributes;
  const inbox = channels.some(({ channel, status: sent }) => channel === 'in-app' && sent === 'sent');
  const ways = channels.map(({ channel, status: sent }) =>
    t(`blocks.reportSchedule.delivery.channel.${sent}`, {
      channel: CHANNELS.includes(channel) ? t(`blocks.reportSchedule.channel.${channel}`) : channel,
    }),
  );
  return (
    <li data-testid="kn-report-schedule-delivery" data-status={status} className="flex flex-col gap-1 py-2 text-sm">
      <span className="flex flex-wrap items-center gap-2">
        <span className="break-words font-medium">{name ?? t('blocks.reportSchedule.who.former')}</span>
        {kind === 'user' ? null : (
          <span className="text-muted-fg text-xs">{t(`blocks.reportSchedule.who.kind.${kind}`)}</span>
        )}
        <Badge tone={TONES[status] ?? 'neutral'} label={t(`blocks.reportSchedule.delivery.status.${status}`)} />
      </span>
      {reason === null || reason === 'mailRefused' ? null : (
        <span className="text-muted-fg">{t(`blocks.reportSchedule.delivery.reason.${reason}`)}</span>
      )}
      {refused || reason === 'mailRefused' ? (
        <span className="text-warning">
          {t(inbox ? 'blocks.reportSchedule.delivery.refused' : 'blocks.reportSchedule.delivery.refusedOnly')}
        </span>
      ) : null}
      {ways.length === 0 ? null : <span className="text-muted-fg text-xs">{ways.join(' · ')}</span>}
    </li>
  );
}
