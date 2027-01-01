/** The Scheduled tab of Reports, and the administrator's list (kn-dev spec p11/06 R19, R24, R30). */
import { AlertDialog, Badge, Button, EmptyState, Skeleton, toast, useLocale } from '@kn/ui';
import { useInfiniteQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { RouteLink, useBlocks } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { ADMIN, Failed, REPORT, RUNS, State, saidOf, useAsked, useMoment, usePort, useScheduleT } from './context.tsx';
import { cronWords } from './cron.ts';
import type { Paged, SchedulePort } from './port.ts';
import type { Registration, Schedule, Subscription } from './types.ts';

export function ReportScheduleListNode({ props }: ViewComponentProps): ReactNode {
  return <ReportScheduleList scope={props['scope'] === 'workspace' ? 'workspace' : 'mine'} />;
}

export interface ReportScheduleListProps {
  /** `mine`: what the person sends and gets. `workspace`: every schedule, for Manage Reports. */
  readonly scope?: 'mine' | 'workspace';
  readonly port?: SchedulePort | undefined;
}

export function ReportScheduleList({ scope = 'mine', port: given }: ReportScheduleListProps): ReactNode {
  const t = useScheduleT();
  const port = usePort(given);
  const { permissions } = useBlocks();
  const manages = permissions.systemPermissions['MANAGE_REPORTS'] === true;
  if (scope === 'workspace') {
    return manages ? (
      <Workspace port={port} />
    ) : (
      <p data-testid="kn-report-schedules-forbidden" className="m-0 text-sm">
        {t('blocks.reportSchedule.admin.forbidden')}
      </p>
    );
  }
  return (
    <div data-testid="kn-report-schedules" className="flex min-w-0 flex-col gap-6">
      <Sent port={port} />
      <Got port={port} />
      {manages ? (
        <RouteLink route={ADMIN} testId="kn-report-schedules-all" className="self-start text-primary text-sm underline">
          {t('blocks.reportSchedule.list.all')}
        </RouteLink>
      ) : null}
    </div>
  );
}

function usePages<T>(key: string, read: (page: number, signal: AbortSignal) => Promise<Paged<T>>) {
  return useInfiniteQuery({
    queryKey: ['report-schedules', key],
    queryFn: ({ pageParam, signal }) => read(pageParam, signal),
    initialPageParam: 1,
    getNextPageParam: (last: Paged<T>, _: unknown, page: number) => (last.more ? page + 1 : undefined),
    retry: false,
  });
}

/** One list: while it loads, when it failed, when it is empty, and its next page. */
function Pages<T extends { readonly id: string }>({
  pages,
  empty,
  children,
}: {
  readonly pages: ReturnType<typeof usePages<T>>;
  readonly empty: ReactNode;
  readonly children: (rows: readonly T[]) => ReactNode;
}): ReactNode {
  const t = useScheduleT();
  if (pages.isPending) return <Skeleton className="h-24 w-full" />;
  if (pages.isError) return <Failed onRetry={() => void pages.refetch()} />;
  const rows = [...new Map(pages.data.pages.flatMap((page) => page.rows).map((row) => [row.id, row])).values()];
  const more = pages.hasNextPage ? (
    <Button
      variant="secondary"
      className="self-start"
      testId="kn-report-schedules-more"
      disabled={pages.isFetchingNextPage}
      onClick={() => void pages.fetchNextPage()}
    >
      {t('blocks.reportSchedule.more')}
    </Button>
  ) : null;
  // A page may hold nothing to show here while the next one does.
  if (rows.length === 0) return more ?? empty;
  return (
    <>
      {children(rows)}
      {more}
    </>
  );
}

function Group({
  id,
  title,
  children,
}: {
  readonly id: string;
  readonly title: string;
  readonly children: ReactNode;
}): ReactNode {
  return (
    <section aria-labelledby={id} data-testid={id} className="flex min-w-0 flex-col gap-3">
      <h2 id={id} className="m-0 font-semibold text-base">
        {title}
      </h2>
      {children}
    </section>
  );
}

const rowClass = 'flex flex-wrap items-center gap-x-4 gap-y-2 rounded-md border border-border px-3 py-3 text-sm';

function Sent({ port }: { readonly port: SchedulePort }): ReactNode {
  const t = useScheduleT();
  const pages = usePages<Schedule>('sent', (page, signal) => port.schedules(page, signal));
  return (
    <Group id="kn-report-schedules-sent" title={t('blocks.reportSchedule.list.mine')}>
      <Pages
        pages={pages}
        empty={
          <EmptyState
            title={t('blocks.reportSchedule.list.mineNone')}
            description={t('blocks.reportSchedule.list.mineNoneHelp')}
          />
        }
      >
        {(rows) => (
          <ul className="m-0 flex list-none flex-col gap-2 p-0">
            {rows.map((row) => (
              <SentRow key={row.id} schedule={row} />
            ))}
          </ul>
        )}
      </Pages>
    </Group>
  );
}

function SentRow({ schedule: { id, attributes } }: { readonly schedule: Schedule }): ReactNode {
  const t = useScheduleT();
  const locale = useLocale();
  const moment = useMoment(attributes.timeZone);
  const { name, reportTitle, cron, active, pausedReason, nextRunAt, lastResult } = attributes;
  return (
    <li data-testid="kn-report-schedules-row" className={rowClass}>
      <span className="flex min-w-0 flex-1 basis-56 flex-col gap-0.5">
        <RouteLink route={RUNS} params={{ id }} className="break-words font-medium">
          {name ?? reportTitle}
        </RouteLink>
        <span className="text-muted-fg">{cronWords(cron, t, locale)}</span>
        {active && nextRunAt !== null ? (
          <span className="text-muted-fg text-xs">
            {t('blocks.reportSchedule.runs.next', { time: moment(nextRunAt) })}
          </span>
        ) : null}
        {!active && pausedReason !== null ? (
          <span className="text-muted-fg text-xs">{t(`blocks.reportSchedule.paused.${pausedReason}`)}</span>
        ) : null}
        {active && lastResult === 'failed' ? (
          <span className="text-danger text-xs">{t('blocks.reportSchedule.list.lastFailed')}</span>
        ) : null}
      </span>
      <State of={attributes} />
    </li>
  );
}

function Got({ port }: { readonly port: SchedulePort }): ReactNode {
  const t = useScheduleT();
  const pages = usePages<Subscription>('got', async (page, signal) => {
    const { rows, more } = await port.subscriptions(page, signal);
    // Their own are in the list above.
    return { rows: rows.filter(({ attributes }) => !attributes.mine), more };
  });
  return (
    <Group id="kn-report-schedules-got" title={t('blocks.reportSchedule.list.got')}>
      <Pages
        pages={pages}
        empty={
          <EmptyState
            title={t('blocks.reportSchedule.list.gotNone')}
            description={t('blocks.reportSchedule.list.gotNoneHelp')}
          />
        }
      >
        {(rows) => (
          <ul className="m-0 flex list-none flex-col gap-2 p-0">
            {rows.map((row) => (
              <GotRow key={row.id} row={row} port={port} />
            ))}
          </ul>
        )}
      </Pages>
    </Group>
  );
}

function GotRow({ row, port }: { readonly row: Subscription; readonly port: SchedulePort }): ReactNode {
  const t = useScheduleT();
  const locale = useLocale();
  const client = useQueryClient();
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const { reportTitle, senderName, flow, cron, conditional, copy, stopped } = row.attributes;
  const report = row.relationships.report.data;
  const title = reportTitle ?? t('blocks.reportSchedule.list.untitled');
  const turn = async (): Promise<void> => {
    setBusy(true);
    setFailure(null);
    try {
      await port.stop(row.id, !stopped);
      await client.invalidateQueries({ queryKey: ['report-schedules', 'got'] });
      toast(
        t(stopped ? 'blocks.reportSchedule.list.againSaid' : 'blocks.reportSchedule.list.stopSaid', { title }),
        'success',
      );
    } catch (error) {
      setFailure(saidOf(error, t));
    } finally {
      setBusy(false);
    }
  };
  return (
    <li data-testid="kn-report-schedules-subscription" data-stopped={stopped} className={rowClass}>
      <span className="flex min-w-0 flex-1 basis-56 flex-col gap-0.5">
        {report === null || reportTitle === null ? (
          <span className="font-medium">{title}</span>
        ) : (
          <RouteLink route={REPORT} params={{ id: report.id }} className="break-words font-medium">
            {title}
          </RouteLink>
        )}
        <span className="text-muted-fg">
          {flow === null
            ? t('blocks.reportSchedule.list.by', { name: senderName ?? t('blocks.reportSchedule.list.someone') })
            : t('blocks.reportSchedule.list.byFlow', { flow })}
        </span>
        <span className="text-muted-fg text-xs">
          {[
            cron === null ? t('blocks.reportSchedule.list.whenFlowRuns') : cronWords(cron, t, locale),
            ...(conditional ? [t('blocks.reportSchedule.list.onCondition')] : []),
            ...(copy ? [t('blocks.reportSchedule.list.copy')] : []),
          ].join(' · ')}
        </span>
        {stopped ? <span className="text-xs">{t('blocks.reportSchedule.list.stopped')}</span> : null}
        {failure === null ? null : (
          <span role="alert" className="text-danger text-xs">
            {failure}
          </span>
        )}
      </span>
      <Button
        size="sm"
        variant="secondary"
        testId="kn-report-schedules-stop"
        disabled={busy}
        aria-label={t(stopped ? 'blocks.reportSchedule.list.againOf' : 'blocks.reportSchedule.list.stopOf', { title })}
        onClick={() => void turn()}
      >
        {t(stopped ? 'blocks.reportSchedule.list.again' : 'blocks.reportSchedule.list.stop')}
      </Button>
    </li>
  );
}

const COLUMNS = ['report', 'owner', 'data', 'recipients', 'next', 'action'];
// On a phone each row is a card of labelled lines.
const cellClass = 'flex justify-between gap-4 py-0.5 md:table-cell md:px-3 md:py-2 md:align-top';

function Workspace({ port }: { readonly port: SchedulePort }): ReactNode {
  const t = useScheduleT();
  const client = useQueryClient();
  const pages = usePages<Registration>('workspace', (page, signal) => port.registrations(page, signal));
  const moment = useMoment();
  const [asked, setAsked] = useState<Registration | null>(null);
  const from = useAsked(asked !== null);
  const [failure, setFailure] = useState<string | null>(null);
  const owner = ({ attributes }: Registration): string => attributes.ownerName ?? t('blocks.reportSchedule.who.former');
  const stop = async (one: Registration): Promise<void> => {
    setAsked(null);
    setFailure(null);
    try {
      await port.stopForAll(one.id);
      await client.invalidateQueries({ queryKey: ['report-schedules'] });
      toast(t('blocks.reportSchedule.admin.stopped'), 'success');
    } catch (error) {
      setFailure(saidOf(error, t));
    }
  };
  const column = (key: string): string => t(`blocks.reportSchedule.admin.${key}`);
  const label = (key: string): ReactNode => (
    <span aria-hidden="true" className="text-muted-fg md:hidden">
      {column(key)}
    </span>
  );
  return (
    <div data-testid="kn-report-schedules-workspace" className="flex min-w-0 flex-col gap-3">
      <p className="m-0 text-muted-fg text-sm">{t('blocks.reportSchedule.admin.text')}</p>
      {failure === null ? null : (
        <p role="alert" className="m-0 text-danger text-sm">
          {failure}
        </p>
      )}
      <Pages pages={pages} empty={<EmptyState title={t('blocks.reportSchedule.admin.none')} />}>
        {(rows) => (
          <table
            aria-label={t('blocks.reportSchedule.admin.title')}
            className="block w-full border-collapse text-left text-sm md:table"
          >
            <thead className="sr-only md:not-sr-only md:table-header-group">
              <tr>
                {COLUMNS.map((key) => (
                  <th key={key} scope="col" className="px-3 py-2 font-medium text-muted-fg">
                    {key === 'action' ? <span className="sr-only">{column(key)}</span> : column(key)}
                  </th>
                ))}
              </tr>
            </thead>
            <tbody className="block md:table-row-group">
              {rows.map((row) => {
                const { reportTitle, data, recipients, domains, active, nextRunAt, pausedReason } = row.attributes;
                return (
                  <tr
                    key={row.id}
                    data-testid="kn-report-schedules-registration"
                    className="mb-2 block rounded-md border border-border p-3 md:mb-0 md:table-row md:rounded-none md:border-0 md:border-t"
                  >
                    <td className={cellClass}>
                      <span className="break-words font-medium">{reportTitle}</span>
                    </td>
                    <td className={cellClass}>
                      {label('owner')}
                      <span>{owner(row)}</span>
                    </td>
                    <td className={cellClass}>
                      {label('data')}
                      <span>{column(`data.${data}`)}</span>
                    </td>
                    <td className={cellClass}>
                      {label('recipients')}
                      <span>
                        {recipients}
                        {domains.length === 0 ? null : (
                          <Badge
                            className="ms-2"
                            tone="warning"
                            label={t('blocks.reportSchedule.admin.outside', { domains: domains.join(', ') })}
                          />
                        )}
                      </span>
                    </td>
                    <td className={cellClass}>
                      {label('next')}
                      <span>{active && nextRunAt !== null ? moment(nextRunAt) : <State of={row.attributes} />}</span>
                    </td>
                    <td className={cellClass}>
                      {pausedReason === 'stoppedByAdmin' ? null : (
                        <Button
                          size="sm"
                          variant="secondary"
                          testId="kn-report-schedules-stop-all"
                          aria-label={t('blocks.reportSchedule.admin.stopOf', { title: reportTitle, name: owner(row) })}
                          onClick={({ currentTarget }) => {
                            from.current = currentTarget;
                            setAsked(row);
                          }}
                        >
                          {column('stop')}
                        </Button>
                      )}
                    </td>
                  </tr>
                );
              })}
            </tbody>
          </table>
        )}
      </Pages>
      <AlertDialog
        open={asked !== null}
        onOpenChange={(open) => {
          if (!open) setAsked(null);
        }}
        testId="kn-report-schedules-stop-dialog"
        title={t('blocks.reportSchedule.admin.stopTitle')}
        description={
          asked === null
            ? ''
            : t('blocks.reportSchedule.admin.stopText', { title: asked.attributes.reportTitle, name: owner(asked) })
        }
        confirmLabel={column('stop')}
        cancelLabel={t('blocks.reportSchedule.cancel')}
        confirmTestId="kn-report-schedules-stop-yes"
        tone="danger"
        onConfirm={() => {
          if (asked !== null) void stop(asked);
        }}
      />
    </div>
  );
}
