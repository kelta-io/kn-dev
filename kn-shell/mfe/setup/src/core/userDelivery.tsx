// P2/17 explicit user-delivery commands. No mount effect, automatic retry or credential URL.
import type { RecordActionProps } from '@kn/shell-api';
import { type IssuerAnswer, useIssuer, useMessages } from '@kn/shell-api/setup';
import { Button, Dialog, ErrorMessage, useT } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';

type Command = 'user-invitations' | 'admin-password-resets';
type Outcome = 'confirm' | 'pending' | 'queued' | 'failed';
const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const UUID = /^[0-9a-f]{8}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{4}-[0-9a-f]{12}$/i;

const onlyKeys = (value: Record<string, unknown>, keys: readonly string[]): boolean =>
  Object.keys(value).length === keys.length && keys.every((key) => Object.hasOwn(value, key));

// RFC3339 UTC including calendar validity. Date.parse alone normalizes impossible dates.
function utcDateTime(value: unknown): boolean {
  if (typeof value !== 'string') return false;
  const parts = /^(\d{4})-(\d{2})-(\d{2})[Tt](\d{2}):(\d{2}):(\d{2})(?:\.\d+)?Z$/.exec(value);
  if (!parts) return false;
  const [year, month, day, hour, minute, second] = parts.slice(1).map(Number);
  if (
    year === undefined ||
    month === undefined ||
    day === undefined ||
    hour === undefined ||
    minute === undefined ||
    second === undefined
  )
    return false;
  const leap = year % 4 === 0 && (year % 100 !== 0 || year % 400 === 0);
  const days = [31, leap ? 29 : 28, 31, 30, 31, 30, 31, 31, 30, 31, 30, 31][month - 1];
  return (
    days !== undefined &&
    day >= 1 &&
    day <= days &&
    hour <= 23 &&
    minute <= 59 &&
    (second <= 59 || (second === 60 && hour === 23 && minute === 59))
  );
}

/** Closed protocol receipt. Never display arbitrary response attributes or error text. */
export function queuedDelivery(answer: IssuerAnswer, type: Command): boolean {
  if (
    answer.status !== 202 ||
    !object(answer.body) ||
    !Object.hasOwn(answer.body, 'data') ||
    Object.keys(answer.body).some((key) => !['data', 'jsonapi', 'meta', 'links'].includes(key)) ||
    ['jsonapi', 'meta', 'links'].some(
      (key) => Object.hasOwn(answer.body as object, key) && !object((answer.body as Record<string, unknown>)[key]),
    ) ||
    !object(answer.body.data)
  )
    return false;
  const data = answer.body.data;
  if (
    !onlyKeys(data, ['type', 'id', 'attributes']) ||
    data.type !== type ||
    typeof data.id !== 'string' ||
    !UUID.test(data.id) ||
    data.id === '00000000-0000-0000-0000-000000000000' ||
    !object(data.attributes) ||
    !onlyKeys(data.attributes, ['state', 'expiresAt'])
  )
    return false;
  return data.attributes.state === 'PENDING' && utcDateTime(data.attributes.expiresAt);
}

function failureMessage(answer: IssuerAnswer): string {
  const errors = object(answer.body) && Array.isArray(answer.body.errors) ? answer.body.errors : [];
  const first = object(errors[0]) ? errors[0] : {};
  if (answer.status === 409 && first.code === 'CREDENTIAL_EXISTS') return 'core.userDelivery.hasPassword';
  if (answer.status === 409 && first.code === 'CREDENTIAL_MISSING') return 'core.userDelivery.noPassword';
  if (answer.status === 403) return 'core.userDelivery.denied';
  return 'core.userDelivery.unconfirmed';
}

function UserDeliveryDialog({ record, close, command }: RecordActionProps & { readonly command: Command }): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const issuer = useIssuer();
  const reset = command === 'admin-password-resets';
  const [outcome, setOutcome] = useState<Outcome>('confirm');
  const [requestId, setRequestId] = useState<string | null>(null);
  const [failure, setFailure] = useState('core.userDelivery.unconfirmed');
  const started = useRef(false);
  const submit = async (): Promise<void> => {
    // Disable synchronously, including double clicks before React's next render.
    if (started.current) return;
    started.current = true;
    setOutcome('pending');
    try {
      const answer = await (reset ? issuer.resetUserPassword(record.id) : issuer.inviteUser(record.id));
      setRequestId(answer.requestId);
      setFailure(failureMessage(answer));
      setOutcome(queuedDelivery(answer, command) ? 'queued' : 'failed');
    } catch {
      setOutcome('failed');
    }
  };
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={t(reset ? 'core.userDelivery.resetTitle' : 'core.userDelivery.inviteTitle')}
      description={t(reset ? 'core.userDelivery.resetEffect' : 'core.userDelivery.inviteEffect')}
      testId={reset ? 'user-reset-dialog' : 'user-invite-dialog'}
      footer={
        <>
          <Button variant="secondary" onClick={close} testId="user-delivery-close">
            {t(outcome === 'confirm' ? 'core.userDelivery.cancel' : 'core.userDelivery.close')}
          </Button>
          {outcome === 'confirm' || outcome === 'pending' ? (
            <Button
              variant={reset ? 'danger' : 'primary'}
              disabled={outcome === 'pending'}
              onClick={() => {
                void submit();
              }}
              testId="user-delivery-confirm"
            >
              {t(
                outcome === 'pending'
                  ? 'core.userDelivery.pending'
                  : reset
                    ? 'core.userDelivery.resetConfirm'
                    : 'core.userDelivery.inviteConfirm',
              )}
            </Button>
          ) : null}
        </>
      }
    >
      {outcome === 'queued' ? (
        <p role="status" data-testid="user-delivery-queued">
          {t('core.userDelivery.queued')}
        </p>
      ) : outcome === 'failed' ? (
        <ErrorMessage title={t('core.userDelivery.failed')} detail={t(failure)} requestId={requestId} />
      ) : (
        <p aria-live="polite" aria-busy={outcome === 'pending'}>
          {t(outcome === 'pending' ? 'core.userDelivery.pending' : 'core.userDelivery.explanation')}
        </p>
      )}
    </Dialog>
  );
}

export function UserInvitationDialog(props: RecordActionProps): ReactNode {
  return <UserDeliveryDialog {...props} command="user-invitations" />;
}
export function UserPasswordResetDialog(props: RecordActionProps): ReactNode {
  return <UserDeliveryDialog {...props} command="admin-password-resets" />;
}
