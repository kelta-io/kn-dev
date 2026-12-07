// The bulk-job record actions (kn-dev spec p6/09 C14, C12, C17) on the seeded page
// `core.bulk-jobs.detail`: Cancel sends C14's `PATCH {status: "CANCELLED"}` after a confirm,
// shown only while the job is not final; Download fetches C12's results route through the API
// client with `Accept: text/csv` and saves the answer as a file, shown once the job has started.
// `visible` reads the record's `status` alone; the server decides (owner scope, `409
// BULK_JOB_FINAL`). The dialogs are a lazy chunk, loaded when the user picks the action. All copy
// is `ui-messages` rows of area `app` that kn-core seeds, so a tenant rewords it as data.
import type { RecordAction, RecordActionProps } from '@kn/blocks';
import type { JsonApiResource } from '@kn/sdk';
import { createElement, lazy, type ReactNode, Suspense } from 'react';
import { lazyWithReload } from '../boot/chunk.ts';

export const BULK_JOB_CANCEL = 'core.bulk-jobs.cancel';
export const BULK_JOB_DOWNLOAD = 'core.bulk-jobs.download';

/** The copy keys the actions read: kn-core seeds each (area `app`). */
export const BULK_JOB_COPY = {
  cancel: 'core.bulkJobs.cancel',
  cancelQuestion: 'core.bulkJobs.cancelQuestion',
  keep: 'core.bulkJobs.keep',
  cancelled: 'core.bulkJobs.cancelled',
  final: 'core.bulkJobs.error.final',
  download: 'core.bulkJobs.download',
  downloading: 'core.bulkJobs.downloading',
  downloadFailed: 'core.bulkJobs.error.download',
} as const;

/** Every `ui-messages` key the shell's bulk-job code reads. */
export const BULK_JOB_COPY_KEYS: readonly string[] = Object.values(BULK_JOB_COPY);

/** A job's statuses that take no further row (spec p6/09 → Lifecycle). */
const FINAL: ReadonlySet<string> = new Set(['COMPLETED', 'FAILED', 'CANCELLED']);

function statusOf(record: JsonApiResource): string | null {
  const status = record.attributes?.status;
  return typeof status === 'string' ? status : null;
}

/** Cancel: a `QUEUED` or `RUNNING` job (C14); a final one answers `409 BULK_JOB_FINAL`. */
export function cancelVisible(record: JsonApiResource): boolean {
  const status = statusOf(record);
  return status !== null && !FINAL.has(status);
}

/** Download: a job whose batches started, so it may have results (C12); a queued one has none. */
export function downloadVisible(record: JsonApiResource): boolean {
  const status = statusOf(record);
  return status !== null && status !== 'QUEUED';
}

/** The file a download is saved as when the answer names none (C12's `Content-Disposition`). */
export function resultsFileName(id: string): string {
  return `bulk-job-${id}-results.csv`;
}

const LazyCancel = lazy(
  lazyWithReload(async () => ({ default: (await import('./BulkJobDialogs.tsx')).BulkJobCancelDialog })),
);
const LazyDownload = lazy(
  lazyWithReload(async () => ({ default: (await import('./BulkJobDialogs.tsx')).BulkJobDownloadDialog })),
);

function CancelDialog(props: RecordActionProps): ReactNode {
  return createElement(Suspense, { fallback: null }, createElement(LazyCancel, props));
}

function DownloadDialog(props: RecordActionProps): ReactNode {
  return createElement(Suspense, { fallback: null }, createElement(LazyDownload, props));
}

export const bulkJobCancelAction: RecordAction = {
  key: BULK_JOB_CANCEL,
  labelKey: BULK_JOB_COPY.cancel,
  visible: ({ record }) => cancelVisible(record),
  Dialog: CancelDialog,
};

export const bulkJobDownloadAction: RecordAction = {
  key: BULK_JOB_DOWNLOAD,
  labelKey: BULK_JOB_COPY.download,
  visible: ({ record }) => downloadVisible(record),
  Dialog: DownloadDialog,
};
