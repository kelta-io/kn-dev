// The confirmation every privileged action of the setup blocks uses (spec p2/41 R19): the target's
// display value, read from the server, stands in the dialog on its own line (`confirm-dialog-target`),
// outside any message row, so an edited message cannot hide or rename what the action hits. The flow
// is spec p1/11's (§Errors), as `@kn/blocks`' `ConfirmDialog`: confirm (`confirm-dialog-confirm`),
// run; on `409 CONFIRMATION_REQUIRED` a second dialog says how many records go and runs it again
// with `force`; any other error shows in the dialog.
import { classifyError, isApiError } from '@kn/sdk';
import { AlertDialog, ErrorMessage, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';

export interface PrivilegedConfirmProps {
  readonly open: boolean;
  readonly onOpenChange: (open: boolean) => void;
  readonly title: string;
  readonly description: string;
  /** The target's display value as the server returned it; shown as text, never in a message. */
  readonly target: string;
  /** Default "Delete". */
  readonly confirmLabel?: string | undefined;
  readonly tone?: 'danger' | 'primary' | undefined;
  /** Runs the action; `force` is true on the second run, after `409 CONFIRMATION_REQUIRED`. */
  readonly onConfirm: (force: boolean) => Promise<void>;
  /** After the action succeeded and the dialog closed. */
  readonly onDone?: (() => void) | undefined;
  /** Shown under the target, such as a diff. */
  readonly children?: ReactNode;
  /** A block's own test ids (kn-dev spec p4/09 Annex B); the defaults are `confirm-dialog-*`. */
  readonly testIds?:
    | {
        readonly dialog?: string | undefined;
        readonly target?: string | undefined;
        readonly confirm?: string | undefined;
      }
    | undefined;
  /** A refusal the caller words itself, such as a list of blockers; null for the default message. */
  readonly renderError?: ((error: unknown) => ReactNode | null) | undefined;
}

type Stage = { readonly kind: 'confirm' } | { readonly kind: 'cascade'; readonly count: number };

function recordsToDelete(error: unknown): number {
  const records = isApiError(error) ? error.errors[0]?.meta?.records : undefined;
  return typeof records === 'number' ? records : 0;
}

export function PrivilegedConfirm({
  open,
  onOpenChange,
  title,
  description,
  target,
  confirmLabel,
  tone = 'danger',
  onConfirm,
  onDone,
  children,
  testIds,
  renderError,
}: PrivilegedConfirmProps): ReactNode {
  const t = useT();
  const [stage, setStage] = useState<Stage>({ kind: 'confirm' });
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<unknown>(null);

  function close(): void {
    setStage({ kind: 'confirm' });
    setBusy(false);
    setError(null);
    onOpenChange(false);
  }

  async function run(): Promise<void> {
    setBusy(true);
    setError(null);
    try {
      await onConfirm(stage.kind === 'cascade');
    } catch (failure) {
      if (classifyError(failure) === 'confirmation-required' && stage.kind === 'confirm') {
        setBusy(false);
        setStage({ kind: 'cascade', count: recordsToDelete(failure) });
        return;
      }
      setBusy(false);
      setError(failure);
      return;
    }
    close();
    onDone?.();
  }

  const body = (
    <>
      <p
        data-testid={testIds?.target ?? 'confirm-dialog-target'}
        className="break-words font-medium font-mono text-fg text-sm"
      >
        {target}
      </p>
      {children}
      {error === null ? null : (renderError?.(error) ?? null) !== null ? (
        renderError?.(error)
      ) : (
        <ErrorMessage
          title={classifyError(error) === 'busy' ? t('blocks.error.busy') : t('blocks.error.title')}
          detail={isApiError(error) ? error.detail : null}
          requestId={isApiError(error) ? error.requestId : null}
        />
      )}
    </>
  );
  const label = confirmLabel ?? t('blocks.delete.confirm');
  return (
    <>
      <AlertDialog
        open={open && stage.kind === 'confirm'}
        onOpenChange={(next) => (next ? onOpenChange(true) : close())}
        title={title}
        description={description}
        confirmLabel={label}
        confirmTestId={testIds?.confirm ?? 'confirm-dialog-confirm'}
        testId={testIds?.dialog}
        tone={tone}
        busy={busy}
        onConfirm={() => void run()}
      >
        {body}
      </AlertDialog>
      <AlertDialog
        open={open && stage.kind === 'cascade'}
        onOpenChange={(next) => (next ? onOpenChange(true) : close())}
        title={t('blocks.delete.cascadeTitle')}
        description={t('blocks.delete.cascade', { count: stage.kind === 'cascade' ? stage.count : 0 })}
        confirmLabel={label}
        confirmTestId={testIds?.confirm ?? 'confirm-dialog-confirm'}
        testId={testIds?.dialog}
        tone={tone}
        busy={busy}
        onConfirm={() => void run()}
      >
        {body}
      </AlertDialog>
    </>
  );
}
