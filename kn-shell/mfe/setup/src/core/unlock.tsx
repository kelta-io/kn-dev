// `core.users.unlock` (kn-dev spec p5/04 C12): the admin unlock, one confirmed
// `POST {issuer}/account-unlocks` through `useIssuer()`. No mount effect and no automatic retry.
import type { RecordActionProps } from '@kn/shell-api';
import { type IssuerAnswer, useIssuer, useMessages } from '@kn/shell-api/setup';
import { Button, Dialog, ErrorMessage, useT } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';

type Outcome =
  | { readonly kind: 'confirm' }
  | { readonly kind: 'pending' }
  | { readonly kind: 'unlocked'; readonly wasLocked: boolean }
  | { readonly kind: 'refused'; readonly detail: string | null; readonly requestId: string | null };

const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** `wasLocked` of a `201` `account-unlocks` answer, or `null` when the answer is not one. */
export function unlockOutcome(answer: IssuerAnswer): boolean | null {
  if (answer.status !== 201 || !object(answer.body) || !object(answer.body.data)) return null;
  const data = answer.body.data;
  if (data.type !== 'account-unlocks' || !object(data.attributes)) return null;
  const wasLocked = data.attributes.wasLocked;
  return typeof wasLocked === 'boolean' ? wasLocked : null;
}

/** The first error object's `detail`, as the server wrote it, or `null`. */
function errorDetail(answer: IssuerAnswer): string | null {
  const errors = object(answer.body) && Array.isArray(answer.body.errors) ? answer.body.errors : [];
  const first: unknown = errors[0];
  return object(first) && typeof first.detail === 'string' && first.detail !== '' ? first.detail : null;
}

export function UserUnlockDialog({ record, close }: RecordActionProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const issuer = useIssuer();
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'confirm' });
  const started = useRef(false);
  const submit = async (): Promise<void> => {
    // Disable synchronously, including double clicks before React's next render.
    if (started.current) return;
    started.current = true;
    setOutcome({ kind: 'pending' });
    try {
      const answer = await issuer.unlockUser(record.id);
      const wasLocked = unlockOutcome(answer);
      setOutcome(
        wasLocked === null
          ? { kind: 'refused', detail: errorDetail(answer), requestId: answer.requestId }
          : { kind: 'unlocked', wasLocked },
      );
    } catch {
      setOutcome({ kind: 'refused', detail: null, requestId: null });
    }
  };
  const open = outcome.kind === 'confirm' || outcome.kind === 'pending';
  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) close();
      }}
      title={t('core.unlock.title')}
      description={t('core.unlock.effect')}
      testId="user-unlock-dialog"
      footer={
        <>
          <Button variant="secondary" onClick={close} testId="user-unlock-close">
            {t(outcome.kind === 'confirm' ? 'core.unlock.cancel' : 'core.unlock.close')}
          </Button>
          {open ? (
            <Button
              variant="primary"
              disabled={outcome.kind === 'pending'}
              onClick={() => {
                void submit();
              }}
              testId="user-unlock-confirm"
            >
              {t(outcome.kind === 'pending' ? 'core.unlock.pending' : 'core.unlock.confirm')}
            </Button>
          ) : null}
        </>
      }
    >
      {outcome.kind === 'unlocked' ? (
        <p role="status" data-testid="user-unlock-outcome">
          {t(outcome.wasLocked ? 'core.unlock.unlocked' : 'core.unlock.notLocked')}
        </p>
      ) : outcome.kind === 'refused' ? (
        <ErrorMessage
          title={t('core.unlock.failed')}
          detail={outcome.detail ?? t('core.unlock.unconfirmed')}
          requestId={outcome.requestId}
        />
      ) : (
        <p aria-live="polite" aria-busy={outcome.kind === 'pending'}>
          {outcome.kind === 'pending' ? t('core.unlock.pending') : null}
        </p>
      )}
    </Dialog>
  );
}
