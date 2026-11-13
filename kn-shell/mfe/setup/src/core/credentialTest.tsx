// A credential test (kn-dev spec p3/05 C15, C21): the record action `core.credentials.test` on a
// tenant credential, and the platform credentials block's Test. One explicit confirm posts one
// `credential-tests` (or `platform-credential-tests`) resource with the credential relationship;
// nothing runs on mount and nothing retries. The answer shows only its closed status and code,
// never the destination's answer, a server detail or the secret.
import { ApiError } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import type { RecordActionProps } from '@kn/shell-api';
import { useMessages } from '@kn/shell-api/setup';
import { Badge, Button, Dialog, ErrorMessage, useT } from '@kn/ui';
import { useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useRef, useState } from 'react';
import { CREDENTIAL_TESTS, PLATFORM_CREDENTIAL_TESTS, PLATFORM_CREDENTIALS } from '../api.ts';
import { SETUP_MESSAGES } from '../i18n.ts';
import { codeSegment, type TestResult, testResult } from './credentials.ts';

/** Where a test is posted: the tenant's tests or the platform's. */
export interface TestTarget {
  readonly path: `/api/${string}`;
  readonly type: string;
}

export const TENANT_TESTS: TestTarget = { path: `/api/${CREDENTIAL_TESTS}`, type: CREDENTIAL_TESTS };
export const PLATFORM_TESTS: TestTarget = {
  path: `/api/admin/${PLATFORM_CREDENTIAL_TESTS}`,
  type: PLATFORM_CREDENTIAL_TESTS,
};

type Outcome =
  | { readonly kind: 'confirm' }
  | { readonly kind: 'pending' }
  | { readonly kind: 'done'; readonly result: TestResult }
  | { readonly kind: 'failed'; readonly message: string; readonly seconds?: number; readonly requestId: string | null };

/** The message of a refused test: the closed codes only, never the server's detail. */
function refusal(error: unknown): Extract<Outcome, { kind: 'failed' }> {
  if (!(error instanceof ApiError)) {
    return { kind: 'failed', message: 'core.credentialTest.unconfirmed', requestId: null };
  }
  const { requestId } = error;
  if (error.status === 429 && error.code === 'CREDENTIAL_TEST_TOO_SOON') {
    return error.retryAfterMs === null
      ? { kind: 'failed', message: 'core.credentialTest.tooSoon', requestId }
      : {
          kind: 'failed',
          message: 'core.credentialTest.tooSoonSeconds',
          seconds: Math.max(1, Math.ceil(error.retryAfterMs / 1000)),
          requestId,
        };
  }
  if (error.status === 422 && error.code === 'CREDENTIAL_TYPE_NOT_TESTABLE') {
    return { kind: 'failed', message: 'core.credentialTest.notTestable', requestId };
  }
  if (error.status === 404) {
    return { kind: 'failed', message: 'core.credentialTest.notFound', requestId };
  }
  if (error.status === 403) {
    return { kind: 'failed', message: 'core.credentialTest.denied', requestId };
  }
  return { kind: 'failed', message: 'core.credentialTest.unconfirmed', requestId };
}

export interface CredentialTestDialogProps {
  readonly target: TestTarget;
  /** The credential's resource type (`credentials` or `platform-credentials`) and id. */
  readonly credential: { readonly type: string; readonly id: string };
  /** The credential's label, as the list or record shows it. */
  readonly label: string;
  readonly close: () => void;
  /** After a recorded test: the credential's `lastTest*` attributes changed. */
  readonly onTested?: () => void;
}

export function CredentialTestDialog({
  target,
  credential,
  label,
  close,
  onTested,
}: CredentialTestDialogProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const api = useApi();
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'confirm' });
  const started = useRef(false);
  const run = async (): Promise<void> => {
    // Disable synchronously, including a double click before React's next render.
    if (started.current) return;
    started.current = true;
    setOutcome({ kind: 'pending' });
    try {
      const answer = await api.post<{ readonly data?: { readonly attributes?: unknown } }>(target.path, {
        data: {
          type: target.type,
          relationships: { credential: { data: { type: credential.type, id: credential.id } } },
        },
      });
      const result = testResult(answer.data.data?.attributes);
      setOutcome(
        result === null
          ? { kind: 'failed', message: 'core.credentialTest.unconfirmed', requestId: null }
          : { kind: 'done', result },
      );
      onTested?.();
    } catch (error) {
      setOutcome(refusal(error));
    }
  };
  const confirming = outcome.kind === 'confirm' || outcome.kind === 'pending';
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) close();
      }}
      title={t('core.credentialTest.title', { name: label })}
      description={t('core.credentialTest.effect')}
      testId="credential-test-dialog"
      footer={
        <>
          <Button variant="secondary" onClick={close} testId="credential-test-close">
            {t(outcome.kind === 'confirm' ? 'core.credentialTest.cancel' : 'core.credentialTest.close')}
          </Button>
          {confirming ? (
            <Button
              disabled={outcome.kind === 'pending'}
              onClick={() => {
                void run();
              }}
              testId="credential-test-confirm"
            >
              {t(outcome.kind === 'pending' ? 'core.credentialTest.pending' : 'core.credentialTest.confirm')}
            </Button>
          ) : null}
        </>
      }
    >
      {outcome.kind === 'done' ? (
        <div
          role="status"
          data-testid="credential-test-result"
          data-status={outcome.result.status}
          data-code={outcome.result.code}
          className="grid gap-1"
        >
          <p className="flex items-center gap-2">
            <Badge tone={outcome.result.status === 'PASSED' ? 'success' : 'danger'}>
              {t(outcome.result.status === 'PASSED' ? 'core.credentialTest.passed' : 'core.credentialTest.failed')}
            </Badge>
            <code>{outcome.result.code}</code>
          </p>
          <p>{t(`core.credentialTest.code.${codeSegment(outcome.result.code)}`)}</p>
        </div>
      ) : outcome.kind === 'failed' ? (
        <ErrorMessage
          title={t('core.credentialTest.notRun')}
          detail={t(outcome.message, outcome.seconds === undefined ? {} : { seconds: outcome.seconds })}
          requestId={outcome.requestId}
          testId="error-message"
        />
      ) : (
        <p aria-live="polite" aria-busy={outcome.kind === 'pending'}>
          {t(outcome.kind === 'pending' ? 'core.credentialTest.pending' : 'core.credentialTest.explanation')}
        </p>
      )}
    </Dialog>
  );
}

const labelOf = (attributes: Readonly<Record<string, unknown>>, id: string): string =>
  typeof attributes.displayName === 'string' && attributes.displayName !== ''
    ? attributes.displayName
    : typeof attributes.name === 'string'
      ? attributes.name
      : id;

/** `core.credentials.test` on a credential's record page: its tests, then the record re-read. */
export function CredentialTestRecordDialog({ collection, record, close }: RecordActionProps): ReactNode {
  const api = useApi();
  const queries = useQueryClient();
  const platform = record.type === PLATFORM_CREDENTIALS;
  return (
    <CredentialTestDialog
      target={platform ? PLATFORM_TESTS : TENANT_TESTS}
      credential={{ type: record.type, id: record.id }}
      label={labelOf(record.attributes ?? {}, record.id)}
      close={close}
      onTested={() => {
        void queries.invalidateQueries({ queryKey: recordKeys.collection(api.slug, collection) });
      }}
    />
  );
}
