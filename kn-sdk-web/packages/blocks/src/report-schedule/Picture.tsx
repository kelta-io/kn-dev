/** The message beside the form (kn-dev spec p11/06 R17, R28), from the figures the person sees now. */
import { ErrorMessage, Skeleton, useLocale } from '@kn/ui';
import { memo, type ReactNode, useMemo } from 'react';
import { CoreView } from '../view-runtime/CoreView.tsx';
import { ReportChoicesContext, ReportHeadContext } from '../view-runtime/runtime.ts';
import { useScheduleT } from './context.tsx';
import type { Form } from './form.ts';
import { FORMATS } from './HowPart.tsx';
import type { PageNode, ReportInfo, Result } from './types.ts';

const FIGURES = 6;

/** What a message holds of a page: its first figures and its first chart. */
export function partsOf(nodes: readonly PageNode[]): readonly PageNode[] {
  const all: PageNode[] = [];
  const walk = (list: readonly PageNode[]): void => {
    for (const node of list) {
      all.push(node);
      for (const slot of Object.values(node.slots ?? {})) walk(slot);
    }
  };
  walk(nodes);
  return [
    ...all.filter(({ type }) => type === 'kn.stat').slice(0, FIGURES),
    ...all.filter(({ type }) => type === 'kn.chart').slice(0, 1),
  ];
}

/** The shared core runs the page it is given with these values: no host can hand it figures. */
const Figures = memo(function Figures({
  report,
  values,
}: {
  readonly report: ReportInfo;
  /** The chosen values, as JSON. */
  readonly values: string;
}): ReactNode {
  const target = useMemo(() => {
    const { page, id } = report;
    const nodes = partsOf(page.layout.nodes);
    const given = {
      id,
      page: {
        ...page,
        title: '',
        description: null,
        summary: undefined,
        actions: [],
        layout: { ...page.layout, nodes },
      },
      parameters: JSON.parse(values) as object,
    };
    return { reportPage: { given } } as never;
  }, [report, values]);
  return (
    <ReportHeadContext.Provider value={null}>
      <ReportChoicesContext.Provider value={false}>
        <CoreView target={target} options={{ preview: true, readOnly: true }} />
      </ReportChoicesContext.Provider>
    </ReportHeadContext.Provider>
  );
});

export function Picture({
  report,
  form,
  values,
  result,
  failed,
  onRetry,
  summary,
}: {
  readonly report: ReportInfo;
  readonly form: Form;
  readonly values: string;
  /** `undefined` while it is read. */
  readonly result: Result | null | undefined;
  readonly failed: boolean;
  readonly onRetry: () => void;
  /** The workspace writes summaries, and the report has one. */
  readonly summary: boolean;
}): ReactNode {
  const t = useScheduleT();
  const locale = useLocale();
  const attached = form.channels.includes('email')
    ? FORMATS.filter((format) => form.attach.some((one) => one.format === format))
    : [];
  // Each answer opens a session of its own.
  const run = useMemo(() => ({ result, key: String(result?.ranAt ?? '') }), [result]);
  return (
    <aside
      data-testid="kn-report-schedule-picture"
      aria-labelledby="kn-report-schedule-picture-title"
      className="min-w-0"
    >
      <h2 id="kn-report-schedule-picture-title" className="m-0 font-semibold text-base">
        {t('blocks.reportSchedule.picture')}
      </h2>
      <p className="m-0 mt-1 mb-3 text-muted-fg text-sm">{t('blocks.reportSchedule.picture.note')}</p>
      {/* A picture: nothing in it is pressed or read out part by part. */}
      <div inert className="relative flex flex-col gap-4 overflow-hidden rounded-lg border border-border bg-bg p-4">
        <p className="m-0 break-words font-semibold text-lg">{report.title}</p>
        {run.result === undefined && !failed ? <Skeleton className="h-48 w-full" /> : null}
        {run.result === undefined || run.result === null ? null : (
          <Figures key={run.key} report={report} values={values} />
        )}
        {summary && form.summary ? (
          <p className="m-0 text-muted-fg text-sm italic">{t('blocks.reportSchedule.picture.summary')}</p>
        ) : null}
        <span className="self-start rounded-md bg-primary px-3 py-2 font-medium text-primary-fg text-sm">
          {t('blocks.reportSchedule.picture.open')}
        </span>
        {attached.length === 0 ? null : (
          <p data-testid="kn-report-schedule-attached" className="m-0 text-sm">
            {t('blocks.reportSchedule.picture.files', {
              files: new Intl.ListFormat(locale, { type: 'conjunction' }).format(
                attached.map((format) => t(`blocks.reportSchedule.files.${format}`)),
              ),
            })}
          </p>
        )}
        <p className="m-0 border-border border-t pt-3 text-muted-fg text-xs">
          {form.data === 'copy'
            ? t('blocks.reportSchedule.picture.foot.copy')
            : t('blocks.reportSchedule.picture.foot.own')}
        </p>
      </div>
      {failed ? (
        <div className="mt-3">
          <ErrorMessage
            title={t('blocks.reportSchedule.picture.failed')}
            retryLabel={t('blocks.reportSchedule.retry')}
            onRetry={onRetry}
          />
        </div>
      ) : null}
    </aside>
  );
}
