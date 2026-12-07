// The bulk-job record actions (kn-dev spec p6/09 C12, C14, C17): Cancel shows while the job is not
// final and sends C14's PATCH only; a final job's `409 BULK_JOB_FINAL` reads as words in the dialog.
// Download fetches C12's route with `Accept: text/csv` through the API client and saves the answer
// through the host's `Files` port.
import type { Files, FileToSave } from '@kn/blocks';
import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { SHELL_RECORD_ACTIONS } from '../router/shellActions.ts';
import { type ApiRequest, jsonApi, renderWithShell } from '../testing/shell.tsx';
import {
  BULK_JOB_CANCEL,
  BULK_JOB_DOWNLOAD,
  bulkJobCancelAction,
  bulkJobDownloadAction,
  cancelVisible,
  downloadVisible,
  resultsFileName,
} from './actions.ts';
import { BulkJobCancelDialog, BulkJobDownloadDialog } from './BulkJobDialogs.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';

/** The copy kn-core seeds (`ui-messages.app.en.json`). */
const COPY = {
  'core.bulkJobs.cancel': 'Cancel job',
  'core.bulkJobs.cancelQuestion': 'Stop this job before its next batch? Rows already written stay written.',
  'core.bulkJobs.cancelled': 'Job cancelled',
  'core.bulkJobs.download': 'Download results',
  'core.bulkJobs.downloading': 'Preparing the results file…',
  'core.bulkJobs.error.download': 'The results could not be downloaded.',
  'core.bulkJobs.error.final': 'This job has already ended.',
  'core.bulkJobs.keep': 'Keep job',
};

function job(status: string | null): JsonApiResource {
  return {
    type: 'bulk-jobs',
    id: ID,
    attributes: { status, collection: 'contacts' },
    links: { self: `/acme/api/bulk-jobs/${ID}` },
  } as JsonApiResource;
}

const refusal = (status: number, code: string) => () =>
  jsonApi(status, { errors: [{ status: String(status), code, detail: `detail of ${code}` }] });

const writes = (requests: readonly ApiRequest[]) => requests.filter((request) => request.method === 'PATCH');

function csv(disposition?: string) {
  return () =>
    new Response('row,outcome\n1,SUCCEEDED\n', {
      status: 200,
      headers: {
        'Content-Type': 'text/csv; charset=utf-8; header=present',
        ...(disposition === undefined ? {} : { 'Content-Disposition': disposition }),
      },
    });
}

function savingFiles() {
  const saved: FileToSave[] = [];
  const files: Files = {
    pick: async () => [],
    save: async (file) => {
      saved.push(file);
    },
  };
  return { files, saved };
}

describe('bulk-job record actions (kn-dev spec p6/09 C17)', () => {
  it('are the shell record actions the detail page names', () => {
    expect(SHELL_RECORD_ACTIONS[BULK_JOB_CANCEL]).toBe(bulkJobCancelAction);
    expect(SHELL_RECORD_ACTIONS[BULK_JOB_DOWNLOAD]).toBe(bulkJobDownloadAction);
  });

  it('cancel shows only while the job is not final, download once it started', () => {
    const visible = (status: string | null) => [cancelVisible(job(status)), downloadVisible(job(status))];
    expect(visible('QUEUED')).toEqual([true, false]);
    expect(visible('RUNNING')).toEqual([true, true]);
    expect(visible('COMPLETED')).toEqual([false, true]);
    expect(visible('FAILED')).toEqual([false, true]);
    expect(visible('CANCELLED')).toEqual([false, true]);
    expect(visible(null)).toEqual([false, false]);
    const permissions = { systemPermissions: {}, objectPermissions: {}, fieldPermissions: {} } as never;
    expect(bulkJobCancelAction.visible?.({ collection: 'bulk-jobs', record: job('RUNNING'), permissions })).toBe(true);
    expect(bulkJobDownloadAction.visible?.({ collection: 'bulk-jobs', record: job('QUEUED'), permissions })).toBe(
      false,
    );
  });

  it('cancel sends status CANCELLED only, after the confirm', async () => {
    const close = vi.fn();
    const { user, requests } = renderWithShell(
      <BulkJobCancelDialog collection="bulk-jobs" record={job('RUNNING')} close={close} />,
      {
        messages: COPY,
        api: { [`PATCH /api/bulk-jobs/${ID}`]: () => jsonApi(200, { data: job('CANCELLED') }) },
      },
    );
    const dialog = await screen.findByTestId('bulk-job-cancel');
    expect(dialog).toHaveTextContent(COPY['core.bulkJobs.cancelQuestion']);
    expect(within(dialog).getByRole('button', { name: 'Keep job' })).toBeVisible();
    expect(writes(requests)).toEqual([]);
    await user.click(within(dialog).getByTestId('bulk-job-cancel-confirm'));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    const [write, ...more] = writes(requests);
    expect(more).toEqual([]);
    expect(write?.path).toBe(`/api/bulk-jobs/${ID}`);
    expect(write?.body).toEqual({ data: { type: 'bulk-jobs', id: ID, attributes: { status: 'CANCELLED' } } });
    expect((await screen.findAllByText('Job cancelled')).length).toBeGreaterThan(0);
  });

  it('a final job reads as words, and the dialog stays', async () => {
    const close = vi.fn();
    const { user } = renderWithShell(
      <BulkJobCancelDialog collection="bulk-jobs" record={job('RUNNING')} close={close} />,
      { messages: COPY, api: { [`PATCH /api/bulk-jobs/${ID}`]: refusal(409, 'BULK_JOB_FINAL') } },
    );
    await user.click(await screen.findByTestId('bulk-job-cancel-confirm'));
    expect(await screen.findByTestId('bulk-job-error')).toHaveTextContent('This job has already ended.');
    expect(screen.getByTestId('bulk-job-cancel')).toBeVisible();
    expect(close).not.toHaveBeenCalled();
  });

  it('another refusal shows the server detail', async () => {
    const { user } = renderWithShell(
      <BulkJobCancelDialog collection="bulk-jobs" record={job('QUEUED')} close={() => undefined} />,
      { messages: COPY, api: { [`PATCH /api/bulk-jobs/${ID}`]: refusal(403, 'FORBIDDEN') } },
    );
    await user.click(await screen.findByTestId('bulk-job-cancel-confirm'));
    expect(await screen.findByTestId('bulk-job-error')).toHaveTextContent('detail of FORBIDDEN');
  });

  it('download asks for text/csv and saves the file under the answer name', async () => {
    const { files, saved } = savingFiles();
    const close = vi.fn();
    const { requests } = renderWithShell(
      <BulkJobDownloadDialog collection="bulk-jobs" record={job('COMPLETED')} close={close} />,
      {
        files,
        messages: COPY,
        api: {
          [`GET /api/bulk-jobs/${ID}/results`]: csv(`attachment; filename="bulk-job-${ID}-results.csv"`),
        },
      },
    );
    await waitFor(() => expect(saved).toHaveLength(1));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
    const reads = requests.filter((request) => request.path === `/api/bulk-jobs/${ID}/results`);
    expect(reads).toHaveLength(1);
    expect(reads[0]?.method).toBe('GET');
    expect(reads[0]?.accept).toBe('text/csv');
    expect(saved[0]?.name).toBe(`bulk-job-${ID}-results.csv`);
    expect(saved[0]?.type).toBe('text/csv');
    expect(new TextDecoder().decode(saved[0]?.data as Uint8Array)).toBe('row,outcome\n1,SUCCEEDED\n');
  });

  it('download names the file itself when the answer does not', async () => {
    const { files, saved } = savingFiles();
    renderWithShell(<BulkJobDownloadDialog collection="bulk-jobs" record={job('RUNNING')} close={() => undefined} />, {
      files,
      messages: COPY,
      api: { [`GET /api/bulk-jobs/${ID}/results`]: csv() },
    });
    await waitFor(() => expect(saved).toHaveLength(1));
    expect(saved[0]?.name).toBe(resultsFileName(ID));
    expect(resultsFileName(ID)).toBe(`bulk-job-${ID}-results.csv`);
  });

  it('a failed download shows why and retries', async () => {
    const { files, saved } = savingFiles();
    let answers = 0;
    const close = vi.fn();
    const { user } = renderWithShell(
      <BulkJobDownloadDialog collection="bulk-jobs" record={job('COMPLETED')} close={close} />,
      {
        files,
        messages: COPY,
        api: {
          [`GET /api/bulk-jobs/${ID}/results`]: () => {
            answers += 1;
            return answers === 1 ? refusal(404, 'NOT_FOUND')() : csv()();
          },
        },
      },
    );
    expect(await screen.findByTestId('bulk-job-error')).toHaveTextContent('The results could not be downloaded.');
    expect(saved).toEqual([]);
    await user.click(screen.getByTestId('bulk-job-download-retry'));
    await waitFor(() => expect(saved).toHaveLength(1));
    await waitFor(() => expect(close).toHaveBeenCalledOnce());
  });
});
