// A connector's self-test (kn-dev spec p10/16 R38): the record action `core.connectors.test` on a
// `connectors` item. One explicit confirm posts one `connector-tests` resource naming the connector;
// nothing runs on mount and nothing retries. The answer shows three parts, the credential, one
// safe operation and the signed inbound path, each as `PASSED`, `NOT_APPLICABLE`, `SKIPPED` or a
// closed code, never a vendor's answer, a server detail or a secret.

import type { RecordActionProps } from '@kn/blocks';
import { ApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useMessages } from '@kn/shell-api/setup';
import { Badge, Button, Dialog, ErrorMessage, useT } from '@kn/ui';
import { type ReactNode, useRef, useState } from 'react';
import { CONNECTOR_TESTS } from '../api.ts';
import { SETUP_MESSAGES } from '../i18n.ts';

/** The three parts of a self-test, in the order the dialog lists them. */
export const PARTS = ['credential', 'operation', 'inbound'] as const;
type Part = (typeof PARTS)[number];

/** The answer's values that are not a failure code. */
const NEUTRAL: readonly string[] = ['PASSED', 'NOT_APPLICABLE', 'SKIPPED'];
const CODE = /^[A-Z][A-Z0-9_]{0,63}$/;

export type SelfTest = Readonly<Record<Part, string>>;

/** A self-test from its answer's attributes; a part that is not a closed word is no result. */
export function selfTest(attributes: unknown): SelfTest | null {
  if (typeof attributes !== 'object' || attributes === null) {
    return null;
  }
  const record = attributes as Readonly<Record<string, unknown>>;
  const out: Partial<Record<Part, string>> = {};
  for (const part of PARTS) {
    const value = record[part];
    if (typeof value !== 'string' || !CODE.test(value)) {
      return null;
    }
    out[part] = value;
  }
  return out as SelfTest;
}

/** The message key segment of a value: `NOT_APPLICABLE` is `not-applicable`. */
export const segment = (value: string): string => value.toLowerCase().replaceAll('_', '-');

type Outcome =
  | { readonly kind: 'confirm' }
  | { readonly kind: 'pending' }
  | { readonly kind: 'done'; readonly result: SelfTest }
  | { readonly kind: 'failed'; readonly message: string; readonly requestId: string | null };

/** The message of a refused test: the closed statuses only, never the server's detail. */
function refusal(error: unknown): Extract<Outcome, { kind: 'failed' }> {
  if (!(error instanceof ApiError)) {
    return { kind: 'failed', message: 'core.connectorTest.unconfirmed', requestId: null };
  }
  const { requestId } = error;
  if (error.status === 429) {
    return { kind: 'failed', message: 'core.connectorTest.tooSoon', requestId };
  }
  if (error.status === 404) {
    return { kind: 'failed', message: 'core.connectorTest.notFound', requestId };
  }
  if (error.status === 403) {
    return { kind: 'failed', message: 'core.connectorTest.denied', requestId };
  }
  return { kind: 'failed', message: 'core.connectorTest.unconfirmed', requestId };
}

const labelOf = (attributes: Readonly<Record<string, unknown>>, id: string): string =>
  typeof attributes.displayName === 'string' && attributes.displayName !== ''
    ? attributes.displayName
    : typeof attributes.name === 'string'
      ? attributes.name
      : id;

/** `core.connectors.test` on a connector's page: its self-test, one confirm, one post. */
export function ConnectorTestDialog({ record, close }: RecordActionProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const api = useApi();
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'confirm' });
  const started = useRef(false);
  const attributes = record.attributes ?? {};
  const name = typeof attributes.name === 'string' ? attributes.name : record.id;
  const run = async (): Promise<void> => {
    // Disable synchronously, including a double click before React's next render.
    if (started.current) return;
    started.current = true;
    setOutcome({ kind: 'pending' });
    try {
      const answer = await api.post<{ readonly data?: { readonly attributes?: unknown } }>(`/api/${CONNECTOR_TESTS}`, {
        data: { type: CONNECTOR_TESTS, attributes: { connector: name } },
      });
      const result = selfTest(answer.data.data?.attributes);
      setOutcome(
        result === null
          ? { kind: 'failed', message: 'core.connectorTest.unconfirmed', requestId: null }
          : { kind: 'done', result },
      );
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
      title={t('core.connectorTest.title', { name: labelOf(attributes, record.id) })}
      description={t('core.connectorTest.effect')}
      testId="connector-test-dialog"
      footer={
        <>
          <Button variant="secondary" onClick={close} testId="connector-test-close">
            {t(outcome.kind === 'confirm' ? 'core.connectorTest.cancel' : 'core.connectorTest.close')}
          </Button>
          {confirming ? (
            <Button
              disabled={outcome.kind === 'pending'}
              onClick={() => {
                void run();
              }}
              testId="connector-test-confirm"
            >
              {t(outcome.kind === 'pending' ? 'core.connectorTest.pending' : 'core.connectorTest.confirm')}
            </Button>
          ) : null}
        </>
      }
    >
      {outcome.kind === 'done' ? (
        <ul role="status" data-testid="connector-test-result" className="grid gap-2">
          {PARTS.map((part) => {
            const value = outcome.result[part];
            return (
              <li key={part} data-testid={`connector-test-${part}`} data-value={value} className="grid gap-1">
                <p className="flex items-center gap-2">
                  <strong>{t(`core.connectorTest.part.${part}`)}</strong>
                  <Badge tone={value === 'PASSED' ? 'success' : NEUTRAL.includes(value) ? 'neutral' : 'danger'}>
                    {t(
                      NEUTRAL.includes(value)
                        ? `core.connectorTest.value.${segment(value)}`
                        : 'core.connectorTest.failed',
                    )}
                  </Badge>
                  {NEUTRAL.includes(value) ? null : <code>{value}</code>}
                </p>
              </li>
            );
          })}
        </ul>
      ) : outcome.kind === 'failed' ? (
        <ErrorMessage
          title={t('core.connectorTest.notRun')}
          detail={t(outcome.message)}
          requestId={outcome.requestId}
          testId="error-message"
        />
      ) : (
        <p aria-live="polite" aria-busy={outcome.kind === 'pending'}>
          {t(outcome.kind === 'pending' ? 'core.connectorTest.pending' : 'core.connectorTest.explanation')}
        </p>
      )}
    </Dialog>
  );
}
