// `core.users.mfa` (kn-dev spec p5/05 C13): a user's second factor. The dialog reads
// `GET {issuer}/mfa-factors?filter[user]=` once when it opens, and resets it with one confirmed
// `DELETE {issuer}/mfa-factors/{id}` through `useIssuer()`. A `403 REAUTHENTICATION_REQUIRED` (C11 →
// Step-up) offers a fresh sign-in that comes back to the record; "Also reset the password" sends
// spec p2/17's admin password reset after a reset. The issuer decides every refusal.
import type { RecordActionProps } from '@kn/shell-api';
import { type IssuerAnswer, useIssuer, useMessages } from '@kn/shell-api/setup';
import { Button, Dialog, ErrorMessage, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';
import { queuedDelivery } from './userDelivery.tsx';

/** The served attributes of one `mfa-factors` resource; never a seed or a code. */
export interface MfaFactor {
  readonly id: string;
  readonly enrolledAt: string;
  readonly lastUsedAt: string | null;
  readonly recoveryCodesLeft: number;
  readonly lockedUntil: string | null;
}

type Status =
  | { readonly kind: 'loading' }
  | { readonly kind: 'unreadable'; readonly detail: string | null; readonly requestId: string | null }
  | { readonly kind: 'none' }
  | { readonly kind: 'enrolled'; readonly factor: MfaFactor };

type Reset =
  | { readonly kind: 'idle' }
  | { readonly kind: 'confirm' }
  | { readonly kind: 'pending' }
  | { readonly kind: 'done' }
  | { readonly kind: 'reauthenticate' }
  | { readonly kind: 'refused'; readonly detail: string | null; readonly requestId: string | null };

type Password = 'idle' | 'pending' | 'queued' | 'failed';

const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const text = (value: unknown): string | null => (typeof value === 'string' && value !== '' ? value : null);

/**
 * The factor of a `200` `mfa-factors` list: `null` for an empty list, `undefined` when the answer
 * is not a list of at most one `mfa-factors` resource with its attributes.
 */
export function factorOf(answer: IssuerAnswer): MfaFactor | null | undefined {
  if (answer.status !== 200 || !object(answer.body) || !Array.isArray(answer.body.data)) return undefined;
  const list: unknown[] = answer.body.data;
  if (list.length === 0) return null;
  const first = list[0];
  if (list.length > 1 || !object(first) || first.type !== 'mfa-factors' || !object(first.attributes)) {
    return undefined;
  }
  const { attributes } = first;
  const id = text(first.id);
  const enrolledAt = text(attributes.enrolledAt);
  const left = attributes.recoveryCodesLeft;
  if (id === null || enrolledAt === null || typeof left !== 'number' || !Number.isInteger(left) || left < 0) {
    return undefined;
  }
  return {
    id,
    enrolledAt,
    lastUsedAt: text(attributes.lastUsedAt),
    recoveryCodesLeft: left,
    lockedUntil: text(attributes.lockedUntil),
  };
}

/** The first error object, or an empty one. */
function firstError(answer: IssuerAnswer): Record<string, unknown> {
  const errors = object(answer.body) && Array.isArray(answer.body.errors) ? answer.body.errors : [];
  const first: unknown = errors[0];
  return object(first) ? first : {};
}

function formatDate(value: string): string {
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
}

const locked = (value: string | null): value is string => value !== null && new Date(value).getTime() > Date.now();

export function UserMfaDialog({ record, close }: RecordActionProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const issuer = useIssuer();
  const [status, setStatus] = useState<Status>({ kind: 'loading' });
  const [reset, setReset] = useState<Reset>({ kind: 'idle' });
  const [password, setPassword] = useState<Password>('idle');
  const sending = useRef(false);
  const sendingPassword = useRef(false);

  useEffect(() => {
    let live = true;
    issuer.listMfaFactors(record.id).then(
      (answer) => {
        if (!live) return;
        const factor = factorOf(answer);
        setStatus(
          factor === undefined
            ? { kind: 'unreadable', detail: text(firstError(answer).detail), requestId: answer.requestId }
            : factor === null
              ? { kind: 'none' }
              : { kind: 'enrolled', factor },
        );
      },
      () => {
        if (live) setStatus({ kind: 'unreadable', detail: null, requestId: null });
      },
    );
    return () => {
      live = false;
    };
  }, [issuer, record.id]);

  const submit = async (factorId: string): Promise<void> => {
    // Disable synchronously, including double clicks before React's next render.
    if (sending.current) return;
    sending.current = true;
    setReset({ kind: 'pending' });
    try {
      const answer = await issuer.resetMfaFactor(factorId);
      if (answer.status === 204) {
        setReset({ kind: 'done' });
      } else if (answer.status === 403 && firstError(answer).code === 'REAUTHENTICATION_REQUIRED') {
        sending.current = false;
        setReset({ kind: 'reauthenticate' });
      } else {
        setReset({ kind: 'refused', detail: text(firstError(answer).detail), requestId: answer.requestId });
      }
    } catch {
      setReset({ kind: 'refused', detail: null, requestId: null });
    }
  };

  const resetPassword = async (): Promise<void> => {
    if (sendingPassword.current) return;
    sendingPassword.current = true;
    setPassword('pending');
    try {
      const answer = await issuer.resetUserPassword(record.id);
      setPassword(queuedDelivery(answer, 'admin-password-resets') ? 'queued' : 'failed');
    } catch {
      setPassword('failed');
    }
  };

  const factor = status.kind === 'enrolled' ? status.factor : null;
  const asking = reset.kind === 'confirm' || reset.kind === 'pending';
  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) close();
      }}
      title={t('core.mfa.title')}
      testId="user-mfa-dialog"
      footer={
        <>
          <Button
            variant="secondary"
            onClick={reset.kind === 'confirm' ? () => setReset({ kind: 'idle' }) : close}
            testId="user-mfa-close"
          >
            {t(reset.kind === 'confirm' ? 'core.mfa.cancel' : 'core.mfa.close')}
          </Button>
          {factor !== null && (reset.kind === 'idle' || asking) ? (
            <Button
              variant={asking ? 'primary' : 'secondary'}
              disabled={reset.kind === 'pending'}
              onClick={() => {
                if (reset.kind === 'idle') setReset({ kind: 'confirm' });
                else void submit(factor.id);
              }}
              testId="user-mfa-reset"
            >
              {t(
                reset.kind === 'pending'
                  ? 'core.mfa.pending'
                  : reset.kind === 'confirm'
                    ? 'core.mfa.resetConfirm'
                    : 'core.mfa.reset',
              )}
            </Button>
          ) : null}
          {reset.kind === 'reauthenticate' ? (
            <Button variant="primary" onClick={() => issuer.reauthenticate()} testId="user-mfa-sign-in">
              {t('core.mfa.signIn')}
            </Button>
          ) : null}
          {reset.kind === 'done' && (password === 'idle' || password === 'pending') ? (
            <Button
              variant="secondary"
              disabled={password === 'pending'}
              onClick={() => {
                void resetPassword();
              }}
              testId="user-mfa-reset-password"
            >
              {t(password === 'pending' ? 'core.mfa.passwordPending' : 'core.mfa.alsoResetPassword')}
            </Button>
          ) : null}
        </>
      }
    >
      <div className="flex flex-col gap-3">
        {status.kind === 'loading' ? (
          <p aria-live="polite" aria-busy="true" data-testid="user-mfa-loading">
            {t('core.mfa.loading')}
          </p>
        ) : status.kind === 'unreadable' ? (
          <ErrorMessage
            title={t('core.mfa.readFailed')}
            detail={status.detail}
            requestId={status.requestId}
            testId="user-mfa-read-error"
          />
        ) : status.kind === 'none' ? (
          <p data-testid="user-mfa-status">{t('core.mfa.notSetUp')}</p>
        ) : reset.kind === 'done' ? null : (
          <ul data-testid="user-mfa-status" className="m-0 flex list-none flex-col gap-1 p-0">
            <li>{t('core.mfa.enrolledAt', { date: formatDate(status.factor.enrolledAt) })}</li>
            <li>
              {status.factor.lastUsedAt === null
                ? t('core.mfa.notUsed')
                : t('core.mfa.lastUsedAt', { date: formatDate(status.factor.lastUsedAt) })}
            </li>
            <li>{t('core.mfa.codesLeft', { count: status.factor.recoveryCodesLeft })}</li>
            {locked(status.factor.lockedUntil) ? (
              <li>{t('core.mfa.lockedUntil', { date: formatDate(status.factor.lockedUntil) })}</li>
            ) : null}
          </ul>
        )}
        {asking ? <p data-testid="user-mfa-effect">{t('core.mfa.resetEffect')}</p> : null}
        {reset.kind === 'pending' ? (
          <p aria-live="polite" aria-busy="true">
            {t('core.mfa.pending')}
          </p>
        ) : null}
        {reset.kind === 'done' ? (
          <p role="status" data-testid="user-mfa-outcome">
            {t('core.mfa.done')}
          </p>
        ) : null}
        {reset.kind === 'reauthenticate' ? (
          <p role="status" data-testid="user-mfa-reauthenticate">
            {t('core.mfa.reauthenticate')}
          </p>
        ) : null}
        {reset.kind === 'refused' ? (
          <ErrorMessage
            title={t('core.mfa.failed')}
            detail={reset.detail ?? t('core.mfa.unconfirmed')}
            requestId={reset.requestId}
          />
        ) : null}
        {password === 'queued' ? (
          <p role="status" data-testid="user-mfa-password-queued">
            {t('core.mfa.passwordQueued')}
          </p>
        ) : null}
        {password === 'failed' ? <ErrorMessage title={t('core.mfa.passwordFailed')} /> : null}
      </div>
    </Dialog>
  );
}
