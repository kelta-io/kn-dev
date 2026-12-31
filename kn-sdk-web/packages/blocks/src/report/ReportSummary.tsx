/**
 * What is said about a report's figures (kn-dev spec p11/03): the summary above the blocks (R30,
 * R36, R43), and in the drawer of a figure what its change is made of (R43), as bars and as the same
 * figures in a table. The core wrote and formatted every word and number.
 */
import type { RenderModelReportPageChanged, RenderModelReportPageSummary } from '@kn/protocol';
import { Button, cn, Field, Icon, NativeSelect } from '@kn/ui';
import { type ReactNode, useEffect, useId, useRef } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { Change } from './Pivot.tsx';

type Dispatch = ViewComponentProps['dispatch'];

export function Summary({
  summary,
  dispatch,
}: {
  readonly summary: RenderModelReportPageSummary;
  readonly dispatch: Dispatch;
}): ReactNode {
  if (summary.offer !== null) {
    return (
      <div>
        <Button testId="kn-report-summarize" variant="secondary" onClick={() => dispatch('summarize')}>
          <Icon name="sparkles" />
          {summary.offer}
        </Button>
      </div>
    );
  }
  return (
    <section
      data-testid="kn-report-summary"
      data-status={summary.status}
      aria-label={summary.title}
      aria-busy={summary.status === 'writing'}
      className="flex flex-col gap-2 rounded-lg border border-border bg-surface p-4"
    >
      <h2 className="m-0 font-semibold text-base">{summary.title}</h2>
      {summary.writing === null ? null : <p className="m-0 text-muted-fg text-sm">{summary.writing}</p>}
      {summary.text === null ? null : (
        <p
          data-testid="kn-report-summary-text"
          className="m-0 max-w-prose whitespace-pre-line text-sm"
          {...(summary.language === null ? {} : { lang: summary.language })}
        >
          {summary.text}
        </p>
      )}
      {summary.label === null ? null : (
        <p data-testid="kn-report-summary-label" className="m-0 text-muted-fg text-xs">
          {[summary.label, summary.partial].filter((text) => text !== null).join(' ')}
        </p>
      )}
    </section>
  );
}

const BAR: Readonly<Record<RenderModelReportPageChanged['rows'][number]['tone'], string>> = {
  positive: 'bg-success',
  negative: 'bg-danger',
  neutral: 'bg-primary',
};

function Groups({ changed }: { readonly changed: RenderModelReportPageChanged }): ReactNode {
  const { headings, rows } = changed;
  const figure = 'whitespace-nowrap p-2 text-end';
  const head = 'whitespace-nowrap p-2 font-medium text-muted-fg text-xs';
  return (
    <>
      {/* The table below holds the same names and figures. */}
      <div aria-hidden="true" className="flex flex-col gap-2">
        {rows.map((row) => (
          <div key={row.key} data-testid="kn-report-changed-bar" data-tone={row.tone} className="flex flex-col gap-1">
            <span className="flex justify-between gap-2 text-sm">
              <span className="min-w-0 truncate">{row.label}</span>
              <span className="tabular-nums">{row.delta}</span>
            </span>
            <span className="block h-2 rounded-full bg-accent">
              <span className={cn('block h-2 rounded-full', BAR[row.tone])} style={{ width: `${row.bar}%` }} />
            </span>
          </div>
        ))}
      </div>
      {/* biome-ignore lint/a11y/noNoninteractiveTabindex: a wide table's scroll region must be keyboard-scrollable */}
      <section aria-label={`${changed.title}: ${headings.group}`} tabIndex={0} className="overflow-x-auto">
        <table className="w-full border-collapse text-sm tabular-nums">
          <thead>
            <tr className="border-border border-b">
              <th scope="col" className={cn(head, 'text-start')}>
                {headings.group}
              </th>
              <th scope="col" className={cn(head, 'text-end')}>
                {headings.value}
              </th>
              <th scope="col" className={cn(head, 'text-end')}>
                {headings.previous}
              </th>
              <th scope="col" className={cn(head, 'text-end')}>
                {headings.delta}
              </th>
              {headings.share === null ? null : (
                <th scope="col" className={cn(head, 'text-end')}>
                  {headings.share}
                </th>
              )}
            </tr>
          </thead>
          <tbody>
            {rows.map((row) => (
              <tr key={row.key} data-testid="kn-report-changed-row" className="border-accent border-b">
                <th scope="row" className="p-2 text-start font-normal">
                  {row.label}
                </th>
                <td className={figure}>{row.value}</td>
                <td className={figure}>{row.previous}</td>
                <td className={figure}>
                  {row.delta}
                  {row.ratio === null ? null : ` (${row.ratio})`}
                </td>
                {headings.share === null ? null : <td className={figure}>{row.share}</td>}
              </tr>
            ))}
          </tbody>
        </table>
      </section>
    </>
  );
}

export function Changed({
  changed,
  dispatch,
}: {
  readonly changed: RenderModelReportPageChanged;
  readonly dispatch: Dispatch;
}): ReactNode {
  const id = useId();
  const heading = useRef<HTMLHeadingElement>(null);
  const asked = useRef(false);
  const { status, total, choice } = changed;
  const waiting = status === 'idle' || status === 'loading';
  // The button the reader pressed is gone once there is an answer: its heading takes the focus.
  useEffect(() => {
    if (!waiting && asked.current) {
      asked.current = false;
      heading.current?.focus();
    }
  }, [waiting]);
  if (waiting) {
    return (
      <div data-testid="kn-report-changed" data-status={status} className="flex items-center gap-2">
        <Button
          testId="kn-report-changed-ask"
          variant="secondary"
          aria-busy={status === 'loading' ? true : undefined}
          onClick={() => {
            asked.current = true;
            if (status === 'idle') dispatch('explain');
          }}
        >
          {changed.title}
        </Button>
        <span role="status" className="text-muted-fg text-sm">
          {status === 'loading' ? changed.busy : ''}
        </span>
      </div>
    );
  }
  return (
    <section
      data-testid="kn-report-changed"
      data-status={status}
      aria-label={changed.title}
      className="flex flex-col gap-3"
    >
      <h3 ref={heading} tabIndex={-1} className="m-0 font-semibold text-base">
        {changed.title}
      </h3>
      {total === null ? null : (
        <p className="m-0 flex flex-wrap items-baseline gap-2 text-sm">
          <span className="text-muted-fg">{changed.headings.value}</span>
          <span className="font-medium tabular-nums">{total.value}</span>
          <span className="text-muted-fg">{changed.headings.previous}</span>
          <span className="tabular-nums">{total.previous}</span>
          <Change change={{ text: total.ratio ?? total.delta, trend: total.trend, tone: total.tone }} />
        </p>
      )}
      {choice === null ? null : (
        <Field id={id} label={choice.label}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="kn-report-changed-by"
              value={choice.value ?? ''}
              onChange={(event) => dispatch('explainBy', { value: event.target.value })}
            >
              {choice.options.map((option) => (
                <option key={option.value} value={option.value}>
                  {option.label}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      )}
      {changed.rows.length === 0 ? null : <Groups changed={changed} />}
      {changed.note === null ? null : (
        <p role={status === 'error' ? 'alert' : undefined} className="m-0 text-muted-fg text-sm">
          {changed.note}
        </p>
      )}
    </section>
  );
}
