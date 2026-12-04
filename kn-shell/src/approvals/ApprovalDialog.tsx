// The dialog of an approval record action (kn-dev spec p3/12 C2), a lazy chunk: the record page
// loads it when the user picks the action (`approval-dialog`). An optional comment (`approval-comment`, at most
// `approvals.comment-max-length` characters) and a confirm button (`approval-confirm`); recall and
// cancel ask their question in an alert dialog, whose confirm is that confirmation. One write; on
// success the record reloads (its timeline with it) and a toast says what happened. A refusal shows
// in the dialog (`approval-error`) and keeps the comment.
import { type RecordActionProps, useBlocks, useRecordPage } from '@kn/blocks';
import { recordKeys, useApi } from '@kn/sdk/react';
import { AlertDialog, Button, Dialog, ErrorMessage, Field, Textarea, toast, useT } from '@kn/ui';
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useId, useState } from 'react';
import { APPROVAL_COPY, APPROVAL_DIALOG_COPY, type ApprovalKind } from './kinds.ts';
import { type ApprovalRefusal, approvalRefusal, approvalWrite } from './writes.ts';

const MAX_LENGTH_SETTING = 'approvals.comment-max-length';
/** kn-core's default of `approvals.comment-max-length` (spec p3/11 C1), used while the setting is not exposed to clients. */
export const COMMENT_MAX_LENGTH_DEFAULT = 2000;

/** `approvals.comment-max-length` when the caller's settings carry it, else its default; the server checks either way. */
export function commentMaxLength(settings: Readonly<Record<string, unknown>>): number {
  const value = settings[MAX_LENGTH_SETTING];
  return typeof value === 'number' && Number.isInteger(value) && value >= 1 ? value : COMMENT_MAX_LENGTH_DEFAULT;
}

/** The approval collections whose lists show this record's approval (the inbox). */
const APPROVAL_COLLECTIONS = ['approval-requests', 'approval-assignments'] as const;

const CHANGED: ApprovalRefusal = {
  kind: 'known',
  key: APPROVAL_DIALOG_COPY.changed,
  values: {},
  reload: true,
  requestId: null,
};

export function ApprovalDialog({
  kind,
  collection,
  record,
  close,
}: RecordActionProps & { readonly kind: ApprovalKind }): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const { settings } = useBlocks();
  const id = useId();
  const copy = APPROVAL_COPY[kind];
  const [comment, setComment] = useState('');
  const [busy, setBusy] = useState(false);
  const [refusal, setRefusal] = useState<ApprovalRefusal | null>(null);

  const { current } = useRecordPage();
  const reload = (): void => {
    // The block that shows the record reloads it its own way (the core's page, ui-ledger R23).
    if (current?.collection === collection && current.record.id === record.id) {
      current.reload();
      return;
    }
    void queries.invalidateQueries({ queryKey: recordKeys.one(client.slug, collection, record.id) });
  };

  const confirm = async (): Promise<void> => {
    const write = approvalWrite(kind, collection, record, comment);
    if (write === null) {
      setRefusal(CHANGED);
      reload();
      return;
    }
    setBusy(true);
    setRefusal(null);
    try {
      await (write.method === 'post' ? client.post(write.path, write.body) : client.patch(write.path, write.body));
    } catch (error) {
      const refused = approvalRefusal(error);
      setRefusal(refused);
      setBusy(false);
      if (refused.kind === 'known' && refused.reload) {
        reload();
      }
      return;
    }
    reload();
    for (const name of APPROVAL_COLLECTIONS) {
      void queries.invalidateQueries({ queryKey: recordKeys.collection(client.slug, name) });
    }
    toast(t(copy.done), 'success');
    close();
  };

  const error =
    refusal === null ? null : refusal.kind === 'known' ? (
      <ErrorMessage testId="approval-error" title={t(refusal.key, refusal.values)} requestId={refusal.requestId} />
    ) : (
      <ErrorMessage
        testId="approval-error"
        title={t(refusal.busy ? 'blocks.error.busy' : 'blocks.error.title')}
        detail={refusal.busy ? null : refusal.detail}
        requestId={refusal.requestId}
      />
    );
  const field = (
    <Field id={`${id}-comment`} label={t(APPROVAL_DIALOG_COPY.comment)}>
      {(aria) => (
        <Textarea
          {...aria}
          testId="approval-comment"
          value={comment}
          maxLength={commentMaxLength(settings)}
          onChange={(event) => setComment(event.target.value)}
        />
      )}
    </Field>
  );
  const onOpenChange = (open: boolean): void => {
    if (!open) {
      close();
    }
  };

  if (copy.question !== null) {
    return (
      <AlertDialog
        open
        onOpenChange={onOpenChange}
        title={t(copy.label)}
        description={t(copy.question)}
        confirmLabel={t(copy.label)}
        confirmTestId="approval-confirm"
        testId="approval-dialog"
        tone={kind === 'cancel' ? 'danger' : 'primary'}
        busy={busy}
        onConfirm={() => void confirm()}
      >
        {error}
        {field}
      </AlertDialog>
    );
  }
  return (
    <Dialog
      open
      onOpenChange={onOpenChange}
      title={t(copy.label)}
      testId="approval-dialog"
      footer={
        <>
          <Button variant="secondary" onClick={close}>
            {t('ui.dialog.cancel')}
          </Button>
          <Button
            testId="approval-confirm"
            variant={kind === 'reject' ? 'danger' : 'primary'}
            disabled={busy}
            aria-busy={busy || undefined}
            onClick={() => void confirm()}
          >
            {t(copy.label)}
          </Button>
        </>
      }
    >
      <div className="flex flex-col gap-4">
        {error}
        {field}
      </div>
    </Dialog>
  );
}
