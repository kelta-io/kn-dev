/** "Schedule and deliver" (kn-dev spec p11/06 R27, R28): makes a schedule of a report, or changes one. */
import { AlertDialog, Button, Field, Input, PageHeader, Skeleton, toast } from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';
import { RouteLink, useBlocks } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import {
  Failed,
  Gone,
  REPORT,
  RUNS,
  saidOf,
  useAsked,
  usePort,
  useScheduleT,
  useSettled,
  useZone,
} from './context.tsx';
import { type Form, formOf, missingOf, newForm, testedOf, timesOf, writtenOf } from './form.ts';
import { HowPart } from './HowPart.tsx';
import { Picture } from './Picture.tsx';
import { isGone, type SchedulePort } from './port.ts';
import { SendPart } from './SendPart.tsx';
import type { Options, ReportInfo, Schedule } from './types.ts';
import { carried, chosen } from './values.ts';
import { WhenPart } from './WhenPart.tsx';
import { WhoPart } from './WhoPart.tsx';

const textOf = (value: unknown): string | undefined => (typeof value === 'string' && value !== '' ? value : undefined);

export function ReportScheduleNode({ props }: ViewComponentProps): ReactNode {
  return <ReportSchedule report={textOf(props['report'])} schedule={textOf(props['schedule'])} />;
}

export interface ReportScheduleProps {
  /** The report a new schedule sends. */
  readonly report?: string | undefined;
  /** The schedule to change. */
  readonly schedule?: string | undefined;
  /** Stands in for the server in a test or a story. */
  readonly port?: SchedulePort | undefined;
}

export function ReportSchedule({ report, schedule, port: given }: ReportScheduleProps): ReactNode {
  const t = useScheduleT();
  const port = usePort(given);
  const opened = useQuery({
    queryKey: ['report-schedule', 'form', schedule ?? null, report ?? null],
    queryFn: async ({ signal }) => {
      const stored = schedule === undefined ? null : await port.schedule(schedule, signal);
      const id = stored?.relationships.report.data.id ?? report ?? '';
      const [about, options] = await Promise.all([port.report(id, signal), port.options(signal)]);
      return { stored, about, options };
    },
    enabled: schedule !== undefined || report !== undefined,
    // What was open is a form somebody writes in: nothing reads it again under them.
    staleTime: Number.POSITIVE_INFINITY,
    gcTime: 0,
    refetchOnWindowFocus: false,
    retry: false,
  });
  if (schedule === undefined && report === undefined) return <Gone report />;
  if (opened.isPending) {
    return <Skeleton className="h-96 w-full" testId="kn-report-schedule-loading" />;
  }
  if (opened.isError) {
    return isGone(opened.error) ? (
      <Gone report={schedule === undefined} />
    ) : (
      <Failed onRetry={() => void opened.refetch()} />
    );
  }
  const { stored, about, options } = opened.data;
  if (stored === null && !options.delivery.schedules) {
    return (
      <p data-testid="kn-report-schedule-off" className="m-0 text-sm">
        {t('blocks.reportSchedule.off')}
      </p>
    );
  }
  return <Editor key={stored?.id ?? about.id} port={port} stored={stored} about={about} options={options} />;
}

function Editor({
  port,
  stored,
  about,
  options,
}: {
  readonly port: SchedulePort;
  readonly stored: Schedule | null;
  readonly about: ReportInfo;
  readonly options: Options;
}): ReactNode {
  const t = useScheduleT();
  const client = useQueryClient();
  const { navigation, permissions, userId } = useBlocks();
  const zone = useZone();
  const [form, setForm] = useState<Form>(() =>
    stored === null
      ? newForm(
          userId,
          zone,
          chosen(about.page.parameters, (name) => navigation.query?.(name) ?? null),
        )
      : formOf(stored),
  );
  /** The report as it was left: with the values its reader had chosen. */
  const back = carried(about.page.parameters, (name) => navigation.query?.(name) ?? null);
  const [tried, setTried] = useState(false);
  const [asking, setAsking] = useState(false);
  const asked = useAsked(asking);
  const [busy, setBusy] = useState<'test' | 'save' | null>(null);
  const [failure, setFailure] = useState<string | null>(null);
  const change = (part: Partial<Form>): void => {
    setForm((before) => ({ ...before, ...part }));
    setFailure(null);
  };
  const missing = missingOf(form);
  const shown = tried ? missing : [];
  const { delivery } = options;

  const values = useSettled(JSON.stringify(form.parameters));
  const figures = useQuery({
    queryKey: ['report-schedule', 'figures', about.id, values],
    queryFn: ({ signal }) => port.figures(about.id, JSON.parse(values), signal),
    refetchOnWindowFocus: false,
    retry: false,
  });
  const calendars = useQuery({
    queryKey: ['report-schedule', 'calendars'],
    queryFn: ({ signal }) => port.calendars(signal),
    refetchOnWindowFocus: false,
    // A person who may not read calendars has none to choose.
    retry: false,
  });
  const times = useSettled(JSON.stringify(timesOf(form)));
  const preview = useQuery({
    queryKey: ['report-schedule', 'preview', about.id, times],
    queryFn: ({ signal }) => port.preview(about.id, JSON.parse(times), signal),
    enabled: !missing.includes('weekdays'),
    refetchOnWindowFocus: false,
    placeholderData: (before) => before,
    retry: false,
  });
  const summary = options.summaries && about.page.summary === true;
  const stopped = stored?.attributes.pausedReason === 'stoppedByAdmin';
  const changed = stored?.attributes.pausedReason === 'copyChanged';

  const save = async (): Promise<void> => {
    setAsking(false);
    setBusy('save');
    try {
      const written = writtenOf(form);
      const saved = stored === null ? await port.create(about.id, written) : await port.update(stored.id, written);
      await client.invalidateQueries({ queryKey: ['report-schedules'] });
      toast(t(stored === null ? 'blocks.reportSchedule.started' : 'blocks.reportSchedule.saved'), 'success');
      navigation.navigate(RUNS, { id: saved.id });
    } catch (error) {
      setFailure(saidOf(error, t, delivery.minIntervalMinutes));
      // Someone named lately may not open it: the preview says who.
      void preview.refetch();
    } finally {
      setBusy(null);
    }
  };
  const complete = (): boolean => {
    setTried(true);
    if (missing.length === 0) return true;
    setFailure(t('blocks.reportSchedule.missing'));
    return false;
  };
  const submit = (button: HTMLElement): void => {
    if (!complete()) return;
    if (form.data === 'copy') {
      asked.current = button;
      setAsking(true);
    } else void save();
  };
  const test = async (): Promise<void> => {
    if (!complete()) return;
    setBusy('test');
    setFailure(null);
    try {
      await port.test(about.id, testedOf(form));
      toast(t('blocks.reportSchedule.tested'), 'success');
    } catch (error) {
      setFailure(saidOf(error, t, delivery.minIntervalMinutes));
    } finally {
      setBusy(null);
    }
  };
  const people = preview.data?.people;
  return (
    <div data-testid="kn-report-schedule" className="flex min-w-0 flex-col gap-5">
      <PageHeader
        title={t('blocks.reportSchedule.title')}
        description={
          <RouteLink route={REPORT} params={{ id: about.id }} testId="kn-report-schedule-report">
            {about.title}
          </RouteLink>
        }
      />
      {stopped || changed ? (
        <p
          data-testid="kn-report-schedule-note"
          role="status"
          className="m-0 rounded-md border border-warning bg-surface p-3 text-sm"
        >
          {t(stopped ? 'blocks.reportSchedule.error.stopped' : 'blocks.reportSchedule.changed')}
        </p>
      ) : null}
      <div className="grid min-w-0 gap-6 lg:grid-cols-[minmax(0,3fr)_minmax(0,2fr)]">
        <div className="flex min-w-0 flex-col gap-4">
          <WhenPart
            form={form}
            change={change}
            calendars={calendars.data ?? []}
            leastMinutes={delivery.minIntervalMinutes}
            next={preview.data?.next}
            nextFailed={preview.isError ? saidOf(preview.error, t, delivery.minIntervalMinutes) : null}
            missing={missing.includes('weekdays')}
          />
          <SendPart
            form={form}
            change={change}
            page={about.page}
            result={figures.data}
            amountMissing={shown.includes('amount')}
          />
          <WhoPart
            form={form}
            change={change}
            me={userId}
            report={about.id}
            keeps={about.keeps}
            options={delivery}
            preview={preview.data}
            port={port}
            missing={shown.includes('recipients')}
            onShared={() => void preview.refetch()}
          />
          <HowPart
            form={form}
            change={change}
            page={about.page}
            files={permissions.systemPermissions['EXPORT_REPORTS'] === true}
            summaries={options.summaries}
            missing={shown.includes('channels')}
          />
          <Field
            id="kn-report-schedule-name"
            label={t('blocks.reportSchedule.name')}
            description={t('blocks.reportSchedule.nameHelp')}
          >
            {(aria) => (
              <Input
                {...aria}
                testId="kn-report-schedule-name"
                maxLength={200}
                value={form.name}
                onChange={({ target }) => change({ name: target.value })}
              />
            )}
          </Field>
        </div>
        <Picture
          report={about}
          form={form}
          values={values}
          result={figures.data}
          failed={figures.isError}
          onRetry={() => void figures.refetch()}
          summary={summary}
        />
      </div>
      <div className="sticky bottom-0 flex flex-col gap-2 border-border border-t bg-bg py-3">
        {failure === null ? null : (
          <p role="alert" data-testid="kn-report-schedule-failure" className="m-0 text-danger text-sm">
            {failure}
          </p>
        )}
        <div className="flex flex-wrap gap-2">
          <Button
            testId="kn-report-schedule-start"
            disabled={busy !== null || stopped}
            onClick={({ currentTarget }) => submit(currentTarget)}
          >
            {t(
              stored === null
                ? 'blocks.reportSchedule.start'
                : changed
                  ? 'blocks.reportSchedule.saveAgain'
                  : 'blocks.reportSchedule.save',
            )}
          </Button>
          <Button
            variant="secondary"
            testId="kn-report-schedule-test"
            disabled={busy !== null || !delivery.schedules}
            onClick={() => void test()}
          >
            {t('blocks.reportSchedule.test')}
          </Button>
          <Button asChild variant="ghost">
            {stored === null ? (
              <RouteLink route={REPORT} params={{ id: about.id }} query={back}>
                {t('blocks.reportSchedule.cancel')}
              </RouteLink>
            ) : (
              <RouteLink route={RUNS} params={{ id: stored.id }}>
                {t('blocks.reportSchedule.cancel')}
              </RouteLink>
            )}
          </Button>
        </div>
      </div>
      <AlertDialog
        open={asking}
        onOpenChange={setAsking}
        testId="kn-report-schedule-confirm"
        title={t('blocks.reportSchedule.confirm.title')}
        description={
          people === undefined
            ? t('blocks.reportSchedule.confirm.textAny')
            : t('blocks.reportSchedule.confirm.text', { count: people })
        }
        confirmLabel={t('blocks.reportSchedule.confirm.yes')}
        cancelLabel={t('blocks.reportSchedule.cancel')}
        confirmTestId="kn-report-schedule-confirm-yes"
        tone="primary"
        onConfirm={() => void save()}
      />
    </div>
  );
}
