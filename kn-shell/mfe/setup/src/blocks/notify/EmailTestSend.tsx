// `kn.email-test-send` (kn-dev spec p5/12 C14): a test send through the tenant's mail path. Send
// posts the template to `POST /api/notify/email-messages`, then reads the message once a second
// until it is `SENT` or `FAILED`, for at most 30 s, and shows its status, the relay that carried it
// and the code that starts `lastError`, in a live region. It never shows rendered content or the
// rest of `lastError`. Without `SEND_EMAIL` there is no Send button; without `VIEW_EMAIL_LOG` the
// block shows "queued" and reads nothing. The server's checks are the authority.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { isApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { usePermissions } from '@kn/shell-api';
import { Button, Field, Input, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useEffect, useRef, useState } from 'react';
import { EMAIL_MESSAGES, EMAIL_MESSAGES_PATH } from '../../api.ts';
import { text } from '../pages/props.ts';

export const DEFAULT_TEMPLATE = 'notify.relay_test';
/** How often a sent message is read again, and for how long at most. */
export const POLL_MS = 1000;
export const POLL_LIMIT_MS = 30_000;

const FINAL = new Set(['SENT', 'FAILED']);

interface Message {
  readonly status: string;
  readonly relay: string | null;
  readonly code: string | null;
}

type Outcome =
  | { readonly kind: 'idle' }
  | { readonly kind: 'sending' }
  | { readonly kind: 'queued' }
  | { readonly kind: 'watching'; readonly id: string; readonly message: Message | null }
  | { readonly kind: 'stopped'; readonly message: Message | null }
  | { readonly kind: 'failed'; readonly detail: string };

/** The code that starts a `lastError` (`RELAY_AUTH_REJECTED: …` → `RELAY_AUTH_REJECTED`), never its text. */
export function errorCode(lastError: unknown): string | null {
  if (typeof lastError !== 'string') return null;
  const match = /^[A-Z][A-Z0-9_]*/.exec(lastError);
  return match === null ? null : match[0];
}

function messageOf(attributes: Readonly<Record<string, unknown>>): Message {
  return {
    status: typeof attributes.status === 'string' ? attributes.status : 'QUEUED',
    relay: typeof attributes.relay === 'string' ? attributes.relay : null,
    code: errorCode(attributes.lastError),
  };
}

type Attributes = Readonly<Record<string, unknown>>;
interface Document {
  readonly data: { readonly id: string; readonly attributes?: Attributes };
}

export function EmailTestSend({ props }: ViewComponentProps): ReactNode {
  const templateKey = text(props.templateKey) ?? DEFAULT_TEMPLATE;
  return <TestSend message={() => ({ templateKey })} />;
}

/** One test send of what `message` answers when Send is pressed: the template, and its variables. */
export function TestSend({ message }: { readonly message: () => Attributes | Promise<Attributes> }): ReactNode {
  const t = useT();
  const api = useApi();
  const permissions = usePermissions();
  const mayRead = permissions.systemPermissions.VIEW_EMAIL_LOG === true;
  const maySend = permissions.systemPermissions.SEND_EMAIL === true;
  const me = useQuery({
    queryKey: ['email-test-send', 'me', api.slug],
    queryFn: async ({ signal }) => {
      const answer = await api.get<{ readonly data: { readonly attributes?: Attributes } }>('/api/me', { signal });
      const email = answer.data.data.attributes?.email;
      return typeof email === 'string' ? email : '';
    },
    staleTime: Number.POSITIVE_INFINITY,
  });
  const [recipient, setRecipient] = useState<string | null>(null);
  const [outcome, setOutcome] = useState<Outcome>({ kind: 'idle' });
  const started = useRef(0);
  const to = recipient ?? me.data ?? '';

  const watching = outcome.kind === 'watching' ? outcome.id : null;
  useEffect(() => {
    if (watching === null) return;
    const controller = new AbortController();
    let timer: ReturnType<typeof setTimeout> | undefined;
    const read = async (): Promise<void> => {
      try {
        const answer = await api.get<Document>(`${EMAIL_MESSAGES_PATH}/${encodeURIComponent(watching)}`, {
          signal: controller.signal,
          query: { [`fields[${EMAIL_MESSAGES}]`]: 'status,relay,lastError' },
        });
        const message = messageOf(answer.data.data.attributes ?? {});
        if (FINAL.has(message.status)) {
          setOutcome({ kind: 'stopped', message });
          return;
        }
        if (Date.now() - started.current >= POLL_LIMIT_MS) {
          setOutcome({ kind: 'stopped', message });
          return;
        }
        setOutcome({ kind: 'watching', id: watching, message });
      } catch {
        // A failed read is read again on the next tick, within the same 30 s.
        if (controller.signal.aborted) return;
        if (Date.now() - started.current >= POLL_LIMIT_MS) {
          setOutcome({ kind: 'stopped', message: null });
          return;
        }
      }
      timer = setTimeout(() => void read(), POLL_MS);
    };
    timer = setTimeout(() => void read(), POLL_MS);
    return () => {
      controller.abort();
      if (timer !== undefined) clearTimeout(timer);
    };
  }, [api, watching]);

  async function send(): Promise<void> {
    setOutcome({ kind: 'sending' });
    try {
      const answer = await api.post<Document>(EMAIL_MESSAGES_PATH, {
        data: { type: EMAIL_MESSAGES, attributes: { ...(await message()), to } },
      });
      started.current = Date.now();
      setOutcome(mayRead ? { kind: 'watching', id: answer.data.data.id, message: null } : { kind: 'queued' });
    } catch (error) {
      const detail = isApiError(error) ? (error.errors[0]?.detail ?? error.errors[0]?.code ?? '') : '';
      setOutcome({ kind: 'failed', detail: detail === '' ? t('setup.emailTestSend.sendFailed') : detail });
    }
  }

  const shown = outcome.kind === 'watching' || outcome.kind === 'stopped' ? outcome.message : null;
  const busy = outcome.kind === 'sending' || outcome.kind === 'watching';
  return (
    <div data-testid="email-test-send" className="flex flex-col gap-3">
      <Field id="email-test-send-recipient" label={t('setup.emailTestSend.recipient')}>
        {(aria) => (
          <Input
            {...aria}
            type="email"
            testId="email-test-send-recipient"
            value={to}
            disabled={busy}
            onChange={(event) => setRecipient(event.target.value)}
          />
        )}
      </Field>
      {maySend ? (
        <div>
          <Button testId="email-test-send-button" disabled={busy || to.trim() === ''} onClick={() => void send()}>
            {t('setup.emailTestSend.send')}
          </Button>
        </div>
      ) : null}
      <div role="status" aria-live="polite" data-testid="email-test-send-status">
        {outcome.kind === 'sending' ? t('setup.emailTestSend.sending') : null}
        {outcome.kind === 'queued' ? t('setup.emailTestSend.queued') : null}
        {outcome.kind === 'failed' ? outcome.detail : null}
        {outcome.kind === 'watching' && shown === null ? t('setup.emailTestSend.queued') : null}
        {shown === null ? null : (
          <span>
            {t('setup.emailTestSend.result', {
              status: shown.status,
              relay: shown.relay === null ? t('setup.emailTestSend.noRelay') : shown.relay,
            })}
            {shown.code === null ? null : <span data-testid="email-test-send-code"> {shown.code}</span>}
          </span>
        )}
        {outcome.kind === 'stopped' && shown !== null && !FINAL.has(shown.status) ? (
          <span> {t('setup.emailTestSend.stillPending')}</span>
        ) : null}
      </div>
    </div>
  );
}
