/**
 * The list's selection, bulk bar, confirmation, job panel and Export menu, drawn from the
 * `kn.record-list` model (kn-dev spec p8/26 R1–R11, R26). The core owns the selection, the limits,
 * the job and its results; this draws them and maps keys to the model's events (R7): a header and
 * row checkboxes in a multi-select grid (R6), the labelled bar with its polite live region, the one
 * confirmation, the progress and result panel, and the toolbar's Export menu.
 */
import type { RenderModelRecordList } from '@kn/protocol';
import { Button, Checkbox, Dialog, ErrorMessage, Icon, Menu, VisuallyHidden } from '@kn/ui';
import { type KeyboardEvent, type MouseEvent, type ReactNode, useEffect, useRef } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Model = RenderModelRecordList;
type Dispatch = ViewComponentProps['dispatch'];
export type Selection = NonNullable<Model['selection']>;

/** The row checkboxes of a grid, in order. */
const ROW_BOXES = 'tr[data-row-key] [data-select-row]';

/** A keyboard-made click follows the key by well under this long (Shift+Space on a checkbox). */
const KEY_CLICK_MS = 500;

/**
 * What the selection column needs of a table: the grid's attributes and key handler, and the
 * checkboxes. The anchor of a range is the last row the user toggled, a key-mapping detail; the core
 * decides every state (R7).
 */
export function useSelectionGrid(selection: Selection | undefined, dispatch: Dispatch) {
  const anchor = useRef<string | null>(null);
  const keyedAt = useRef(0);
  const count = selection?.count ?? 0;
  useEffect(() => {
    if (count === 0) anchor.current = null;
  }, [count]);

  const range = (to: string, from?: string | null): void => {
    dispatch('selectRange', { from: from ?? anchor.current ?? to, to });
  };

  return {
    /** A row's checkbox changed (a click or Space): the row toggles, or with Shift the range extends. */
    toggle(key: string, event: MouseEvent<HTMLElement> | null): void {
      if (event?.shiftKey === true && anchor.current !== null) {
        event.preventDefault();
        range(key);
        return;
      }
      if (event !== null && event.detail === 0 && Date.now() - keyedAt.current < KEY_CLICK_MS) {
        // The click a Shift+Space key press makes on the button: the range has been sent already.
        event.preventDefault();
        return;
      }
      anchor.current = key;
    },
    onKeyDown(event: KeyboardEvent<HTMLElement>): void {
      if (selection === undefined) return;
      if ((event.ctrlKey || event.metaKey) && event.key.toLowerCase() === 'a') {
        event.preventDefault();
        dispatch('selectPage', { on: true });
        return;
      }
      if (event.key === 'Escape') {
        if (selection.count > 0) {
          event.preventDefault();
          dispatch('clearSelection');
        }
        return;
      }
      const target = event.target as HTMLElement;
      const row = target.closest<HTMLElement>('tr[data-row-key]');
      const key = row?.dataset.rowKey;
      if (event.key === ' ' && event.shiftKey && key !== undefined) {
        event.preventDefault();
        keyedAt.current = Date.now();
        range(key);
        return;
      }
      if (event.key !== 'ArrowDown' && event.key !== 'ArrowUp') return;
      const boxes = Array.from(event.currentTarget.querySelectorAll<HTMLElement>(ROW_BOXES));
      const header = target.closest('th') !== null;
      const at = header ? -1 : boxes.indexOf(target);
      if (!header && at === -1) return;
      const next = boxes[at + (event.key === 'ArrowDown' ? 1 : -1)];
      if (next === undefined) return;
      event.preventDefault();
      next.focus();
      const nextKey = next.closest<HTMLElement>('tr[data-row-key]')?.dataset.rowKey;
      if (event.shiftKey && nextKey !== undefined) range(nextKey, key ?? null);
    },
  };
}

/** The header checkbox: checked, mixed or unchecked, and `selectPage`. */
export function SelectAllCell({ selection, dispatch }: { readonly selection: Selection; readonly dispatch: Dispatch }) {
  return (
    <Checkbox
      testId="select-page"
      aria-label={selection.headerLabel}
      checked={selection.headerState === 'mixed' ? 'indeterminate' : selection.headerState === 'checked'}
      onCheckedChange={() => dispatch('selectPage')}
    />
  );
}

/** The bar: the count, Clear, "Select all N", the actions, the menu; or the over-limit notice. */
export function BulkBar({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const bar = model.bar;
  if (bar === undefined || model.bulkJob !== undefined) return null;
  return (
    <section
      aria-label={bar.label}
      data-testid="bulk-bar"
      className="flex flex-wrap items-center gap-2 rounded-md border border-border bg-surface p-2.5"
    >
      <span className="font-medium text-sm">{bar.countText}</span>
      <Button variant="ghost" size="sm" testId="bulk-clear" onClick={() => dispatch('clearSelection')}>
        {bar.clearLabel}
      </Button>
      {bar.selectAll === null ? null : (
        <Button variant="secondary" size="sm" testId="bulk-select-all" onClick={() => dispatch('selectAllMatching')}>
          {bar.selectAll.label}
        </Button>
      )}
      <div className="ml-auto flex flex-wrap items-center gap-2">
        {bar.actions.map((action) => (
          <Button
            key={action.key}
            variant="secondary"
            size="sm"
            testId={`bulk-action-${action.key}`}
            onClick={() => dispatch('barAction', { key: action.key })}
          >
            {action.icon === undefined ? null : <Icon name={action.icon} />}
            {action.label}
          </Button>
        ))}
        {bar.menu.length === 0 ? null : (
          <Menu
            testId="bulk-menu"
            items={bar.menu.map((action) => ({
              key: action.key,
              label: action.label,
              testId: `bulk-action-${action.key}`,
              ...(action.icon === undefined ? {} : { icon: action.icon }),
              onSelect: () => dispatch('barAction', { key: action.key }),
            }))}
            trigger={
              <Button variant="secondary" size="sm" aria-label={bar.menuLabel}>
                <Icon name="ellipsis" />
              </Button>
            }
          />
        )}
      </div>
      {bar.notice === null ? null : (
        <p role="status" data-testid="bulk-notice" className="m-0 basis-full text-danger text-sm">
          {bar.notice}
        </p>
      )}
    </section>
  );
}

/** The polite live region of the selection: "N selected" (R6). */
export function SelectionAnnouncer({ selection }: { readonly selection: Selection | undefined }): ReactNode {
  if (selection === undefined) return null;
  return (
    <VisuallyHidden>
      <span role="status" aria-live="polite" data-testid="selection-announce">
        {selection.announce ?? ''}
      </span>
    </VisuallyHidden>
  );
}

/** The one confirmation of a selection action (R9, R18). */
export function BulkConfirm({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const confirm = model.bulkConfirm;
  return (
    <Dialog
      open={confirm !== undefined}
      onOpenChange={(open) => {
        if (!open) dispatch('cancelBulk');
      }}
      title={confirm?.title ?? ''}
      description={confirm?.message ?? ''}
      testId="bulk-confirm"
      footer={
        confirm === undefined ? null : (
          <>
            <Button variant="secondary" testId="bulk-cancel" onClick={() => dispatch('cancelBulk')}>
              {confirm.cancelLabel}
            </Button>
            {confirm.check === null ? null : (
              <Button
                variant="secondary"
                testId="bulk-check"
                disabled={confirm.busy}
                onClick={() => dispatch('confirmBulk', { dryRun: true })}
              >
                {confirm.check.label}
              </Button>
            )}
            <Button
              testId="bulk-confirm-run"
              disabled={confirm.busy}
              aria-busy={confirm.busy || undefined}
              onClick={() => dispatch('confirmBulk', {})}
            >
              {confirm.confirmLabel}
            </Button>
          </>
        )
      }
    >
      {confirm === undefined ? null : (
        <div className="flex flex-col gap-2">
          {confirm.titles.length === 0 ? null : (
            <ul className="m-0 list-disc pl-5 text-sm">
              {confirm.titles.map((title, index) => (
                // A title may repeat; the position is the list's identity.
                // biome-ignore lint/suspicious/noArrayIndexKey: titles are display text
                <li key={index}>{title}</li>
              ))}
            </ul>
          )}
          {confirm.more === null ? null : <p className="m-0 text-muted-fg text-sm">{confirm.more}</p>}
          {confirm.error === null ? null : (
            <ErrorMessage title={confirm.error.title} detail={confirm.error.detail} testId="bulk-error" />
          )}
        </div>
      )}
    </Dialog>
  );
}

/** The job's progress and result panel, in place of the bar (R11). */
export function BulkJob({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const job = model.bulkJob;
  if (job === undefined) return null;
  const failures = job.failures;
  return (
    <section
      aria-label={job.label}
      data-testid="bulk-job"
      data-status={job.status}
      className="flex flex-col gap-2 rounded-md border border-border bg-surface p-3"
    >
      <div className="flex flex-wrap items-center gap-2">
        <span className="font-medium text-sm">{job.outcome}</span>
        {job.text === null ? null : <span className="text-muted-fg text-sm">{job.text}</span>}
        <div className="ml-auto flex flex-wrap items-center gap-2">
          {job.cancel === null ? null : (
            <Button
              variant="secondary"
              size="sm"
              testId="bulk-job-cancel"
              disabled={job.cancel.busy}
              onClick={() => dispatch('cancelJob')}
            >
              {job.cancel.label}
            </Button>
          )}
          {job.runForReal === null ? null : (
            <Button size="sm" testId="bulk-job-run-for-real" onClick={() => dispatch('runForReal')}>
              {job.runForReal.label}
            </Button>
          )}
          {job.retry === null ? null : (
            <Button size="sm" testId="bulk-job-retry" onClick={() => dispatch('retryFailed')}>
              {job.retry.label}
            </Button>
          )}
          {job.download === null ? null : (
            <Button
              variant="secondary"
              size="sm"
              testId="bulk-job-download"
              onClick={() => dispatch('downloadResults')}
            >
              <Icon name="download" />
              {job.download.label}
            </Button>
          )}
          {job.final ? (
            <Button variant="ghost" size="sm" testId="bulk-job-dismiss" onClick={() => dispatch('dismissJob')}>
              {job.dismissLabel}
            </Button>
          ) : null}
        </div>
      </div>
      <div
        role="progressbar"
        aria-label={job.label}
        aria-valuemin={0}
        aria-valuemax={100}
        aria-valuenow={job.percent}
        className="h-1.5 w-full overflow-hidden rounded-full bg-muted"
      >
        <div className="h-full bg-primary transition-[width]" style={{ width: `${job.percent}%` }} />
      </div>
      {job.narrowed === null ? null : <p className="m-0 text-muted-fg text-xs">{job.narrowed}</p>}
      {failures === null ? null : (
        <div data-testid="bulk-job-failures" className="flex flex-col gap-1">
          <h3 className="m-0 font-medium text-sm">{failures.title}</h3>
          {failures.status === 'loading' ? <p className="m-0 text-muted-fg text-sm">{failures.loadingText}</p> : null}
          {failures.status === 'error' ? (
            <p role="alert" className="m-0 text-danger text-sm">
              {failures.errorText}
            </p>
          ) : null}
          {failures.rows.length === 0 ? null : (
            <ul className="m-0 flex list-none flex-col gap-1 p-0 text-sm">
              {failures.rows.map((row) => (
                <li key={row.key} data-testid={`bulk-failure-${row.key}`} className="flex flex-wrap gap-x-2">
                  <span className="font-medium">{row.title}</span>
                  <span className="text-muted-fg">{row.message}</span>
                </li>
              ))}
            </ul>
          )}
          {failures.more === null ? null : (
            <div>
              <Button variant="ghost" size="sm" testId="bulk-more-failures" onClick={() => dispatch('moreFailures')}>
                {failures.more.label}
              </Button>
            </div>
          )}
        </div>
      )}
    </section>
  );
}

/** Starts a report of what the list shows (kn-dev spec p11/07 R12); the core decides when it is offered. */
export function ReportButton({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  if (model.report === undefined) return null;
  return (
    <Button variant="secondary" size="sm" testId="report-on-list" onClick={() => dispatch('report')}>
      <Icon name="file-chart-column" />
      {model.report.label}
    </Button>
  );
}

/** The toolbar's Export menu: the view or the selected rows, as CSV or JSON (R26). Absent without `export`. */
export function ExportMenu({ model, dispatch }: { readonly model: Model; readonly dispatch: Dispatch }): ReactNode {
  const menu = model.export;
  if (menu === undefined) return null;
  const inert = menu.disabled !== null;
  const items = menu.items.flatMap((item) =>
    menu.formats.map((format) => ({
      key: `${item.key}-${format.value}`,
      label: `${item.label} · ${format.label}`,
      testId: `export-${item.key}-${format.value}`,
      disabled: item.disabled !== undefined,
      onSelect: () => dispatch('export', { scope: item.key, format: format.value }),
    })),
  );
  return (
    <div className="flex flex-col items-start gap-1">
      <Menu
        items={items}
        trigger={
          <Button
            variant="secondary"
            size="sm"
            testId="export-menu"
            {...(inert ? { 'aria-disabled': true, title: menu.disabled?.reason } : {})}
          >
            <Icon name="download" />
            {menu.label}
          </Button>
        }
      />
      {menu.notice === null ? null : (
        <span data-testid="export-notice" className="text-muted-fg text-xs">
          {menu.notice}
        </span>
      )}
    </div>
  );
}
