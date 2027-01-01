/**
 * `kn.report-page`, the web renderer (kn-dev spec p11/02 R34–R40): a saved report's page from the
 * core's model (`render-models/kn.report-page.v1`). The core owns the run, the address, what each
 * caller may do and every text; this draws them and sends the events back. Only the link copy is
 * the browser's own work. Kn-dev spec p11/03 adds the summary (`ReportSummary.tsx`), the question
 * (`ReportAsk.tsx`) and a draft's conversation beside the report (`ReportDraft.tsx`).
 */
import type { RenderModelReportPage, RenderModelReportPageDrill } from '@kn/protocol';
import { Button, cn, Dialog, Icon, LiveRegion, Menu, Skeleton, Tooltip, toast, useT } from '@kn/ui';
import { type ReactNode, useContext, useEffect, useId, useState } from 'react';
import { RouteLink } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { ChildNodeContext, ReportChoicesContext, ReportHeadContext } from '../view-runtime/runtime.ts';
import { Change } from './Pivot.tsx';
import { AskForm } from './ReportAsk.tsx';
import { QuestionDialog, ShareDialog } from './ReportDialogs.tsx';
import { DraftConversation } from './ReportDraft.tsx';
import { Changed, Summary } from './ReportSummary.tsx';

type Dispatch = ViewComponentProps['dispatch'];
type Notice = RenderModelReportPage['notices'][number];

const NOTICE_TONE: Readonly<Record<Notice['tone'], string>> = {
  info: 'border-info bg-[color-mix(in_srgb,var(--kn-color-info)_12%,var(--kn-color-surface))]',
  success: 'border-success bg-[color-mix(in_srgb,var(--kn-color-success)_12%,var(--kn-color-surface))]',
  warning: 'border-warning bg-[color-mix(in_srgb,var(--kn-color-warning)_12%,var(--kn-color-surface))]',
  danger: 'border-danger bg-[color-mix(in_srgb,var(--kn-color-danger)_12%,var(--kn-color-surface))]',
};

const ACTION_ICON: Readonly<Record<string, string>> = {
  refresh: 'refresh-cw',
  share: 'share-2',
  copy: 'copy',
  save: 'save',
  saveChanges: 'save',
  saveAsNew: 'copy-plus',
  edit: 'pencil',
  schedule: 'calendar-clock',
};

/** What a draft's page is for: the one action that keeps it. */
const PRIMARY: ReadonlySet<string> = new Set(['save', 'saveChanges']);

function NoticeBar({ notice, dispatch }: { readonly notice: Notice; readonly dispatch: Dispatch }): ReactNode {
  return (
    <div
      role={notice.tone === 'danger' ? 'alert' : 'status'}
      data-testid="kn-report-notice"
      data-key={notice.key}
      data-tone={notice.tone}
      className={cn(
        'flex flex-wrap items-center justify-between gap-2 rounded-md border px-3 py-2 text-fg text-sm',
        NOTICE_TONE[notice.tone],
      )}
    >
      <span className="min-w-0 flex-1">{notice.text}</span>
      <span className="flex gap-2">
        {notice.action === null ? null : (
          <Button variant="secondary" size="sm" onClick={() => dispatch('notice', { key: notice.key })}>
            {notice.action}
          </Button>
        )}
        {notice.dismissLabel === null ? null : (
          <Button
            variant="ghost"
            size="icon"
            aria-label={notice.dismissLabel}
            onClick={() => dispatch('dismiss', { key: notice.key })}
          >
            <Icon name="x" />
          </Button>
        )}
      </span>
    </div>
  );
}

/** One button of the bar: a link for an action that is a page of its own, off with its reason when it may not run. */
function BarAction({
  action,
  busy,
  dispatch,
}: {
  readonly action: RenderModelReportPage['actions'][number];
  readonly busy: boolean;
  readonly dispatch: Dispatch;
}): ReactNode {
  const reasonId = useId();
  const variant = PRIMARY.has(action.key) ? 'primary' : 'secondary';
  const label = (
    <>
      <Icon name={ACTION_ICON[action.key] ?? 'circle'} />
      {action.label}
    </>
  );
  if (action.link !== undefined) {
    return (
      <Button asChild testId="kn-report-action" variant={variant}>
        <RouteLink
          data-key={action.key}
          route={action.link.route}
          params={action.link.params}
          query={action.link.query}
        >
          {label}
        </RouteLink>
      </Button>
    );
  }
  if (action.disabled !== undefined) {
    return (
      <>
        <Tooltip content={action.disabled.reason}>
          <Button
            testId="kn-report-action"
            data-key={action.key}
            variant={variant}
            aria-disabled="true"
            aria-describedby={reasonId}
          >
            {label}
          </Button>
        </Tooltip>
        <span id={reasonId} className="sr-only">
          {action.disabled.reason}
        </span>
      </>
    );
  }
  return (
    <Button
      testId="kn-report-action"
      data-key={action.key}
      variant={variant}
      aria-busy={action.key === 'refresh' && busy ? true : undefined}
      onClick={() => dispatch('action', { key: action.key })}
    >
      {label}
    </Button>
  );
}

/** The report as a file (kn-dev spec p11/05 R27). */
function Download({
  download,
  dispatch,
}: {
  readonly download: NonNullable<RenderModelReportPage['download']>;
  readonly dispatch: Dispatch;
}): ReactNode {
  return (
    <Menu
      testId="kn-report-download-menu"
      trigger={
        <Button variant="secondary" testId="kn-report-download">
          <Icon name="download" />
          {download.label}
          <Icon name="chevron-down" />
        </Button>
      }
      items={download.items.map(({ key, label, disabled }) => ({
        key,
        label,
        testId: `kn-report-download-${key}`,
        ...(disabled === undefined ? {} : { disabled: true, hint: disabled.reason }),
        onSelect: () => dispatch('download', { key }),
      }))}
    />
  );
}

/** The browser's own Print takes the page as it is; the line says what is better on paper (R29). */
function PrintLine({
  download,
  dispatch,
}: {
  readonly download: NonNullable<RenderModelReportPage['download']>;
  readonly dispatch: Dispatch;
}): ReactNode {
  const t = useT();
  const [printed, setPrinted] = useState(false);
  useEffect(() => {
    const print = (): void => setPrinted(true);
    window.addEventListener('beforeprint', print);
    return () => window.removeEventListener('beforeprint', print);
  }, []);
  if (!printed) return null;
  return (
    <div
      role="status"
      data-testid="kn-report-print"
      className={cn(
        'flex flex-wrap items-center justify-between gap-2 rounded-md border px-3 py-2 text-fg text-sm print:hidden',
        NOTICE_TONE.info,
      )}
    >
      <span className="min-w-0 flex-1">{t('blocks.report.print')}</span>
      <Button
        variant="secondary"
        size="sm"
        onClick={() => {
          setPrinted(false);
          dispatch('download', { key: 'pdf' });
        }}
      >
        {download.label}
      </Button>
      <Button variant="ghost" size="icon" aria-label={t('blocks.report.dismiss')} onClick={() => setPrinted(false)}>
        <Icon name="x" />
      </Button>
    </div>
  );
}

function Head({ model, dispatch }: { readonly model: RenderModelReportPage; readonly dispatch: Dispatch }): ReactNode {
  const bar = model.actions.filter((action) => action.place === 'bar');
  const menu = model.actions.filter((action) => action.place === 'menu');
  return (
    <header className="flex flex-wrap items-start justify-between gap-3">
      <div className="flex min-w-0 flex-col gap-1">
        <h1 data-testid="kn-report-title" className="m-0 break-words font-semibold text-2xl">
          {model.title}
        </h1>
        {model.description === null ? null : <p className="m-0 text-muted-fg text-sm">{model.description}</p>}
        <p className="m-0 flex flex-wrap gap-x-3 text-muted-fg text-sm">
          {model.audience === '' ? null : <span data-testid="kn-report-audience">{model.audience}</span>}
          {model.built === null ? null : <span data-testid="kn-report-built">{model.built}</span>}
        </p>
      </div>
      <div className="flex flex-wrap items-center gap-2">
        {bar.map((action) => (
          <BarAction key={action.key} action={action} busy={model.busy} dispatch={dispatch} />
        ))}
        {model.download === undefined ? null : <Download download={model.download} dispatch={dispatch} />}
        {menu.length === 0 ? null : (
          <Menu
            testId="kn-report-menu"
            trigger={
              <Button variant="ghost" size="icon" aria-label={model.menuLabel} testId="kn-report-more">
                <Icon name="ellipsis" />
              </Button>
            }
            items={menu.map((action) => ({
              key: action.key,
              label: action.label,
              testId: `kn-report-menu-${action.key}`,
              ...(action.key === 'delete' ? { tone: 'danger' as const } : {}),
              onSelect: () => dispatch('action', { key: action.key }),
            }))}
          />
        )}
      </div>
    </header>
  );
}

function Parameters({
  model,
  dispatch,
}: {
  readonly model: RenderModelReportPage;
  readonly dispatch: Dispatch;
}): ReactNode {
  const Child = useContext(ChildNodeContext);
  const { label, open, closeLabel, items } = model.parameters;
  if (items.length === 0) return null;
  const inputs = (stacked: boolean): ReactNode => (
    <div className={cn('flex gap-3', stacked ? 'flex-col pb-4' : 'flex-wrap items-end')}>
      {items.map((item) => (
        <div key={item.key} data-key={item.key} className="flex min-w-0 items-end gap-1">
          <div className="min-w-0 flex-1">{Child === null ? null : <Child id={item.node} />}</div>
          {item.clearLabel === null ? null : (
            <Button
              testId="kn-report-clear"
              data-key={item.key}
              variant="ghost"
              size="icon"
              aria-label={item.clearLabel}
              onClick={() => dispatch('clear', { key: item.key })}
            >
              <Icon name="x" />
            </Button>
          )}
        </div>
      ))}
    </div>
  );
  if (!model.compact) {
    return (
      <section data-testid="kn-report-parameters" aria-label={label}>
        {inputs(false)}
      </section>
    );
  }
  return (
    <section data-testid="kn-report-parameters" aria-label={label}>
      <div className="flex gap-2 overflow-x-auto pb-1">
        {items.map((item) => (
          <button
            key={item.key}
            type="button"
            data-testid="kn-report-chip"
            data-key={item.key}
            aria-haspopup="dialog"
            className="flex min-h-11 shrink-0 items-center gap-1 rounded-full border border-input-border bg-surface px-3 text-sm"
            onClick={() => dispatch('sheet', { open: true })}
          >
            <span className="text-muted-fg">{item.label}</span>
            <span className="font-medium">{item.text}</span>
          </button>
        ))}
      </div>
      {open ? (
        <Dialog
          open
          presentation="drawer"
          sheet
          testId="kn-report-sheet"
          title={label}
          onOpenChange={(next) => {
            if (!next) dispatch('sheet', { open: false });
          }}
          footer={<Button onClick={() => dispatch('sheet', { open: false })}>{closeLabel}</Button>}
        >
          {inputs(true)}
        </Dialog>
      ) : null}
    </section>
  );
}

function DrillRecords({ drill }: { readonly drill: RenderModelReportPageDrill }): ReactNode {
  const records = drill.records;
  if (records === null) return null;
  if (records.empty !== null) return <p className="m-0 text-muted-fg text-sm">{records.empty}</p>;
  return (
    // biome-ignore lint/a11y/noNoninteractiveTabindex: a wide table's scroll region must be keyboard-scrollable
    <section aria-label={drill.title} tabIndex={0} className="overflow-x-auto">
      <table className="w-full border-collapse text-sm tabular-nums">
        <thead>
          <tr className="border-border border-b">
            {records.columns.map((column, index) => (
              <th
                // biome-ignore lint/suspicious/noArrayIndexKey: a column is its place
                key={index}
                scope="col"
                className={cn(
                  'whitespace-nowrap p-2 font-medium text-muted-fg text-xs',
                  column.numeric ? 'text-end' : 'text-start',
                )}
              >
                {column.label}
              </th>
            ))}
          </tr>
        </thead>
        <tbody>
          {records.rows.map((row) => (
            <tr key={row.key} data-testid="kn-report-drill-row" className="border-accent border-b">
              {row.cells.map((text, index) => (
                // biome-ignore lint/suspicious/noArrayIndexKey: a cell is its column's place
                <td key={index} className={cn('p-2', records.columns[index]?.numeric ? 'text-end' : 'text-start')}>
                  {index === 0 && row.link !== null ? (
                    <RouteLink route={row.link.route} params={row.link.params} query={row.link.query}>
                      {text}
                    </RouteLink>
                  ) : (
                    text
                  )}
                </td>
              ))}
            </tr>
          ))}
        </tbody>
      </table>
    </section>
  );
}

function DrillDrawer({
  drill,
  compact,
  dispatch,
}: {
  readonly drill: RenderModelReportPageDrill;
  readonly compact: boolean;
  readonly dispatch: Dispatch;
}): ReactNode {
  return (
    <Dialog
      open
      presentation="drawer"
      size="lg"
      sheet={compact}
      testId="kn-report-drill"
      title={drill.title}
      onOpenChange={(open) => {
        if (!open) dispatch('close');
      }}
    >
      <div className="flex flex-col gap-3 pb-4">
        {drill.figure === null ? null : (
          <p className="m-0 flex flex-wrap items-baseline gap-2">
            <span className="text-muted-fg text-sm">{drill.figure.label}</span>
            <span data-testid="kn-report-drill-figure" className="font-semibold text-2xl tabular-nums">
              {drill.figure.text}
            </span>
            {drill.change === null ? null : <Change change={drill.change} />}
            {drill.previous === null ? null : <span className="text-muted-fg text-sm">{drill.previous}</span>}
          </p>
        )}
        {drill.moved === null ? null : (
          <p role="status" data-testid="kn-report-drill-moved" className="m-0 text-sm">
            {drill.moved}
          </p>
        )}
        {drill.status === 'loading' ? <Skeleton testId="kn-report-drill-loading" className="h-32 w-full" /> : null}
        {drill.error === null ? null : (
          <p role="alert" className="m-0 text-danger text-sm">
            {drill.error}
          </p>
        )}
        {(drill.changed ?? null) === null ? null : (
          <Changed changed={drill.changed as NonNullable<typeof drill.changed>} dispatch={dispatch} />
        )}
        <DrillRecords drill={drill} />
        {drill.more === null ? null : <p className="m-0 text-muted-fg text-sm">{drill.more}</p>}
        {drill.list === null ? null : (
          <RouteLink
            testId="kn-report-drill-list"
            route={drill.list.link.route}
            params={drill.list.link.params}
            query={drill.list.link.query}
          >
            {drill.list.label}
          </RouteLink>
        )}
      </div>
    </Dialog>
  );
}

/** The page's own address with no choices in it: whoever opens it starts from the report's. */
function pageAddress(): string {
  const url = new URL(window.location.href);
  url.search = '';
  url.hash = '';
  return url.href;
}

/** Under an embedded report (kn-dev spec p11/07 R2, R4): when it was built, what was hidden, and its own page. */
function EmbedLine({ embed }: { readonly embed: NonNullable<RenderModelReportPage['embed']> }): ReactNode {
  const { updated, lines, open } = embed;
  if (updated === null && lines.length === 0 && open === null) return null;
  return (
    <div
      data-testid="kn-report-embed-line"
      className="flex flex-wrap items-baseline justify-between gap-x-3 gap-y-1 text-muted-fg text-xs"
    >
      <span className="flex min-w-0 flex-wrap gap-x-3">
        {updated === null ? null : <span>{updated}</span>}
        {lines.map((line) => (
          <span key={line}>{line}</span>
        ))}
      </span>
      {open === null ? null : (
        <RouteLink
          testId="kn-report-embed-open"
          className="text-primary underline-offset-2 hover:underline"
          aria-label={open.name}
          route={open.link.route}
          params={open.link.params}
          query={open.link.query}
        >
          {open.label}
        </RouteLink>
      )}
    </div>
  );
}

/** `kn.report-page`, the root of a saved report's page. */
export function ReportPageNode({ model, slots, dispatch }: ViewComponentProps<RenderModelReportPage>): ReactNode {
  const t = useT();
  const head = useContext(ReportHeadContext);
  const choices = useContext(ReportChoicesContext);
  if (model === undefined || model === null) {
    return <Skeleton testId="kn-report-loading" className="h-48 w-full" />;
  }
  const embed = model.embed ?? null;
  const body = (
    <div
      data-testid="kn-report-body"
      className={cn(
        // Stats stand side by side, two across in a narrow page; every other block has the whole width.
        'grid gap-4 [&>*:not([data-component="kn.stat"])>*]:col-span-full [&>*>*]:min-w-0',
        model.compact ? 'grid-cols-2' : 'grid-cols-[repeat(auto-fit,minmax(14rem,1fr))]',
      )}
    >
      {slots.children}
    </div>
  );
  if (embed !== null) {
    // Part of another page: what is around it names it, and it announces nothing when it arrives.
    return (
      <div
        data-testid="kn-report-page"
        data-busy={model.busy}
        aria-busy={model.busy}
        className="flex min-w-0 flex-col gap-3"
      >
        <Parameters model={model} dispatch={dispatch} />
        {model.notices.map((notice) => (
          <NoticeBar key={notice.key} notice={notice} dispatch={dispatch} />
        ))}
        {embed.status === 'failed' ? null : body}
        <EmbedLine embed={embed} />
        {model.drill === null ? null : <DrillDrawer drill={model.drill} compact={model.compact} dispatch={dispatch} />}
      </div>
    );
  }
  const copy = (): void => {
    const done = navigator.clipboard?.writeText(pageAddress()) ?? Promise.reject(new Error('no clipboard'));
    done.then(
      () => toast(t('blocks.report.copied'), 'success'),
      () => toast(t('blocks.report.copyFailed'), 'danger'),
    );
  };
  const summary = model.summary ?? null;
  const ask = model.ask ?? null;
  const draft = model.draft ?? null;
  const report = (
    <>
      {choices ? <Parameters model={model} dispatch={dispatch} /> : null}
      {summary === null ? null : <Summary summary={summary} dispatch={dispatch} />}
      {(draft?.empty ?? null) === null ? (
        body
      ) : (
        <p
          data-testid="kn-report-draft-empty"
          className="m-0 rounded-lg border border-border border-dashed p-8 text-center text-muted-fg text-sm"
        >
          {draft?.empty}
        </p>
      )}
    </>
  );
  return (
    <section
      data-testid="kn-report-page"
      data-busy={model.busy}
      aria-label={model.title}
      aria-busy={model.busy}
      className="flex min-w-0 flex-col gap-4"
    >
      {head === undefined ? <Head model={model} dispatch={dispatch} /> : head}
      <LiveRegion message={model.busy ? t('blocks.report.busy') : (model.built ?? '')} />
      {/* Said once, when it is complete: the regions stay, so a new text is a change in them. */}
      <LiveRegion message={summary?.text ?? ''} />
      <LiveRegion message={draft === null ? '' : (draft.progress ?? draft.message?.text ?? '')} />
      {model.download === undefined ? null : <PrintLine download={model.download} dispatch={dispatch} />}
      {model.notices.map((notice) => (
        <NoticeBar key={notice.key} notice={notice} dispatch={dispatch} />
      ))}
      {draft === null ? (
        <>
          {report}
          {ask === null ? null : <AskForm ask={ask} dispatch={dispatch} />}
        </>
      ) : (
        <div className={cn('grid gap-6', !model.compact && 'lg:grid-cols-[minmax(18rem,22rem)_minmax(0,1fr)]')}>
          <DraftConversation draft={draft} ask={ask} dispatch={dispatch} />
          <div className="flex min-w-0 flex-col gap-4">{report}</div>
        </div>
      )}
      {model.dialog === null ? null : <QuestionDialog dialog={model.dialog} dispatch={dispatch} />}
      {model.share === null ? null : <ShareDialog share={model.share} dispatch={dispatch} onCopy={copy} />}
      {model.drill === null ? null : <DrillDrawer drill={model.drill} compact={model.compact} dispatch={dispatch} />}
    </section>
  );
}
