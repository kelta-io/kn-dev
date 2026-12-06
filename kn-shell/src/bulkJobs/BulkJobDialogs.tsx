// The bulk-job record actions' dialogs (kn-dev spec p6/09 C12, C14, C17), a lazy chunk.
// Cancel asks first (`bulk-job-cancel`), then sends one `PATCH /api/bulk-jobs/{id}` with
// `{status: "CANCELLED"}` only; on success the record reloads and a toast says so. A refusal shows
// in the dialog (`bulk-job-error`): `409 BULK_JOB_FINAL` in its own words (and the record
// reloads, since it moved on), a busy answer as busy, anything else the generic error.
// Download (`bulk-job-download`) starts at once: one `GET /api/bulk-jobs/{id}/results` through the
// API client's `download` with `Accept: text/csv`, saved through the host's `Files` port under the
// answer's `Content-Disposition` name, else `bulk-job-<id>-results.csv`; the dialog closes when
// the file is handed over, or shows the failure with Retry.
import { type RecordActionProps, useBlocks, useRecordPage } from '@kn/blocks';
import { classifyError, isApiError } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { AlertDialog, Button, Dialog, ErrorMessage, toast, useT } from '@kn/ui';
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { BULK_JOB_COPY, resultsFileName } from './actions.ts';

const BULK_JOBS = 'bulk-jobs';

/** What a refusal shows. */
export type BulkJobRefusal =
  | { readonly kind: 'final'; readonly requestId: string | null }
  | {
      readonly kind: 'generic';
      readonly busy: boolean;
      readonly detail: string | null;
      readonly requestId: string | null;
    };

export function bulkJobRefusal(error: unknown): BulkJobRefusal {
  const requestId = isApiError(error) ? error.requestId : null;
  if (isApiError(error) && error.code === 'BULK_JOB_FINAL') {
    return { kind: 'final', requestId };
  }
  return {
    kind: 'generic',
    busy: classifyError(error) === 'busy',
    detail: isApiError(error) ? error.detail : null,
    requestId,
  };
}

function RefusalMessage({ refusal }: { readonly refusal: BulkJobRefusal }): ReactNode {
  const t = useT();
  if (refusal.kind === 'final') {
    return <ErrorMessage testId="bulk-job-error" title={t(BULK_JOB_COPY.final)} requestId={refusal.requestId} />;
  }
  return (
    <ErrorMessage
      testId="bulk-job-error"
      title={t(refusal.busy ? 'blocks.error.busy' : 'blocks.error.title')}
      detail={refusal.busy ? null : refusal.detail}
      requestId={refusal.requestId}
    />
  );
}

/** Reloads the job the way the block that shows it does, else its cached read. */
function useReload(collection: string, id: string): () => void {
  const client = useApi();
  const queries = useQueryClient();
  const { current } = useRecordPage();
  return () => {
    if (current?.collection === collection && current.record.id === id) {
      current.reload();
      return;
    }
    void queries.invalidateQueries({ queryKey: recordKeys.one(client.slug, collection, id) });
  };
}

export function BulkJobCancelDialog({ collection, record, close }: RecordActionProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const reload = useReload(collection, record.id);
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<BulkJobRefusal | null>(null);

  const confirm = async (): Promise<void> => {
    setBusy(true);
    setRefusal(null);
    try {
      await client.patch(`/api/${BULK_JOBS}/${encodeURIComponent(record.id)}`, {
        data: { type: BULK_JOBS, id: record.id, attributes: { status: 'CANCELLED' } },
      });
    } catch (error) {
      const refused = bulkJobRefusal(error);
      setRefusal(refused);
      setBusy(false);
      if (refused.kind === 'final') {
        reload();
      }
      return;
    }
    reload();
    void queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, BULK_JOBS) });
    toast(t(BULK_JOB_COPY.cancelled), 'success');
    close();
  };

  return (
    <AlertDialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={t(BULK_JOB_COPY.cancel)}
      description={t(BULK_JOB_COPY.cancelQuestion)}
      confirmLabel={t(BULK_JOB_COPY.cancel)}
      cancelLabel={t(BULK_JOB_COPY.keep)}
      confirmTestId="bulk-job-cancel-confirm"
      testId="bulk-job-cancel"
      tone="danger"
      busy={busy}
      onConfirm={() => void confirm()}
    >
      {refusal === null ? null : <RefusalMessage refusal={refusal} />}
    </AlertDialog>
  );
}

export function BulkJobDownloadDialog({ record, close }: RecordActionProps): ReactNode {
  const t = useT();
  const client = useApi();
  const { files } = useBlocks();
  const [refusal, setRefusal] = useState<BulkJobRefusal | null>(null);
  const started = useRef(false);

  const run = useCallback(async (): Promise<void> => {
    setRefusal(null);
    try {
      const answer = await client.download(`/api/${BULK_JOBS}/${encodeURIComponent(record.id)}/results`, {
        accept: 'text/csv',
      });
      await files.save({
        name: answer.fileName ?? resultsFileName(record.id),
        type: 'text/csv',
        data: new Uint8Array(await answer.blob.arrayBuffer()),
      });
    } catch (error) {
      setRefusal(bulkJobRefusal(error));
      return;
    }
    close();
  }, [client, files, record.id, close]);

  useEffect(() => {
    // Once per open: a remount in development must not save the file twice.
    if (started.current) return;
    started.current = true;
    void run();
  }, [run]);

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={t(BULK_JOB_COPY.download)}
      testId="bulk-job-download"
      footer={
        refusal === null ? undefined : (
          <>
            <Button variant="secondary" onClick={close}>
              {t('ui.dialog.close')}
            </Button>
            <Button testId="bulk-job-download-retry" onClick={() => void run()}>
              {t('ui.error.retry')}
            </Button>
          </>
        )
      }
    >
      {refusal === null ? (
        <p role="status" className="m-0 text-muted-fg text-sm">
          {t(BULK_JOB_COPY.downloading)}
        </p>
      ) : (
        <ErrorMessage
          testId="bulk-job-error"
          title={t(refusal.kind === 'generic' && refusal.busy ? 'blocks.error.busy' : BULK_JOB_COPY.downloadFailed)}
          detail={refusal.kind === 'generic' && !refusal.busy ? refusal.detail : null}
          requestId={refusal.requestId}
        />
      )}
    </Dialog>
  );
}
