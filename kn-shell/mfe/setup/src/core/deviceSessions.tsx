// A user's device sessions in setup (kn-dev spec p8/03 R50), through `useIssuer()`:
// `core.users.sessions` lists `GET {issuer}/device-sessions?filter[user]=` (every `links.next`
// page, at most `MAX_PAGES`) with each session's app, its raw user agent, "Signed in" and "Last
// active", and ends one after a confirm (`DELETE {issuer}/device-sessions/{id}`);
// `core.users.sign-out-everywhere` posts one confirmed `{issuer}/user-sign-outs` for the user.
// The issuer decides every refusal (`MANAGE_USERS`); no mount effect writes, nothing retries.
import type { RecordActionProps } from '@kn/blocks';
import { type IssuerAnswer, useIssuer, useMessages } from '@kn/shell-api/setup';
import { Button, Dialog, ErrorMessage, useT } from '@kn/ui';
import { type ReactNode, useCallback, useEffect, useRef, useState } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';

const MAX_PAGES = 20;

export interface UserSession {
  readonly id: string;
  readonly clientName: string;
  readonly userAgent: string | null;
  readonly createdAt: string;
  readonly lastUsedAt: string;
}

const object = (value: unknown): value is Record<string, unknown> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);
const text = (value: unknown): string => (typeof value === 'string' ? value : '');

/** The sessions of a `200` page, or `undefined` when the answer is not a `device-sessions` list. */
export function sessionsOf(answer: IssuerAnswer): UserSession[] | undefined {
  if (answer.status !== 200 || !object(answer.body) || !Array.isArray(answer.body.data)) return undefined;
  const sessions: UserSession[] = [];
  for (const item of answer.body.data as unknown[]) {
    if (!object(item) || item.type !== 'device-sessions' || typeof item.id !== 'string') continue;
    const attributes = object(item.attributes) ? item.attributes : {};
    sessions.push({
      id: item.id,
      clientName: text(attributes.clientName) || text(attributes.clientId),
      userAgent: text(attributes.userAgent) || null,
      createdAt: text(attributes.createdAt),
      lastUsedAt: text(attributes.lastUsedAt),
    });
  }
  return sessions;
}

/** The `page[after]` of `links.next`, or undefined on the last page. */
export function nextAfter(answer: IssuerAnswer): string | undefined {
  const links = object(answer.body) && object(answer.body.links) ? answer.body.links : {};
  if (typeof links.next !== 'string') return undefined;
  try {
    return new URL(links.next, 'https://issuer.invalid').searchParams.get('page[after]') ?? undefined;
  } catch {
    return undefined;
  }
}

function firstError(answer: IssuerAnswer): { readonly detail: string | null } {
  const errors = object(answer.body) && Array.isArray(answer.body.errors) ? answer.body.errors : [];
  const first: unknown = errors[0];
  return { detail: object(first) && typeof first.detail === 'string' && first.detail !== '' ? first.detail : null };
}

function formatDate(value: string): string {
  const date = new Date(value);
  return value === '' || Number.isNaN(date.getTime())
    ? value
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
}

type List =
  | { readonly kind: 'loading' }
  | { readonly kind: 'unreadable'; readonly detail: string | null; readonly requestId: string | null }
  | { readonly kind: 'listed'; readonly sessions: readonly UserSession[] };

type Ending =
  | { readonly kind: 'idle' }
  | { readonly kind: 'confirm'; readonly session: UserSession }
  | { readonly kind: 'pending'; readonly session: UserSession }
  | { readonly kind: 'refused'; readonly detail: string | null; readonly requestId: string | null };

export function UserSessionsDialog({ record, close }: RecordActionProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const issuer = useIssuer();
  const [list, setList] = useState<List>({ kind: 'loading' });
  const [ending, setEnding] = useState<Ending>({ kind: 'idle' });
  const sending = useRef(false);

  const read = useCallback(
    async (live: () => boolean): Promise<void> => {
      const all: UserSession[] = [];
      let after: string | undefined;
      try {
        for (let page = 0; page < MAX_PAGES; page += 1) {
          const answer = await issuer.listDeviceSessions(record.id, after);
          const sessions = sessionsOf(answer);
          if (sessions === undefined) {
            if (live()) setList({ kind: 'unreadable', detail: firstError(answer).detail, requestId: answer.requestId });
            return;
          }
          all.push(...sessions);
          after = nextAfter(answer);
          if (after === undefined) break;
        }
        if (live()) setList({ kind: 'listed', sessions: all });
      } catch {
        if (live()) setList({ kind: 'unreadable', detail: null, requestId: null });
      }
    },
    [issuer, record.id],
  );

  useEffect(() => {
    let live = true;
    void read(() => live);
    return () => {
      live = false;
    };
  }, [read]);

  const end = async (session: UserSession): Promise<void> => {
    // Disable synchronously, including double clicks before React's next render.
    if (sending.current) return;
    sending.current = true;
    setEnding({ kind: 'pending', session });
    try {
      const answer = await issuer.deleteDeviceSession(session.id);
      // A 404 is a session that already ended: the list is read again either way.
      if (answer.status === 204 || answer.status === 404) {
        setEnding({ kind: 'idle' });
      } else {
        setEnding({ kind: 'refused', detail: firstError(answer).detail, requestId: answer.requestId });
      }
      await read(() => true);
    } catch {
      setEnding({ kind: 'refused', detail: null, requestId: null });
    } finally {
      sending.current = false;
    }
  };

  const asking = ending.kind === 'confirm' || ending.kind === 'pending' ? ending.session : null;
  return (
    <Dialog
      open
      onOpenChange={(next) => {
        if (!next) close();
      }}
      title={t('core.deviceSessions.title')}
      testId="user-sessions-dialog"
      footer={
        <>
          <Button
            variant="secondary"
            onClick={ending.kind === 'confirm' ? () => setEnding({ kind: 'idle' }) : close}
            testId="user-sessions-close"
          >
            {t(ending.kind === 'confirm' ? 'core.deviceSessions.cancel' : 'core.deviceSessions.close')}
          </Button>
          {asking !== null ? (
            <Button
              variant="primary"
              disabled={ending.kind === 'pending'}
              onClick={() => {
                void end(asking);
              }}
              testId="user-sessions-confirm"
            >
              {t(ending.kind === 'pending' ? 'core.deviceSessions.pending' : 'core.deviceSessions.signOutConfirm')}
            </Button>
          ) : null}
        </>
      }
    >
      <div className="flex flex-col gap-3">
        {list.kind === 'loading' ? (
          <p aria-live="polite" aria-busy="true" data-testid="user-sessions-loading">
            {t('core.deviceSessions.loading')}
          </p>
        ) : list.kind === 'unreadable' ? (
          <ErrorMessage
            title={t('core.deviceSessions.readFailed')}
            detail={list.detail}
            requestId={list.requestId}
            testId="user-sessions-read-error"
          />
        ) : list.sessions.length === 0 ? (
          <p data-testid="user-sessions-empty">{t('core.deviceSessions.empty')}</p>
        ) : (
          <ul data-testid="user-sessions-list" className="m-0 flex list-none flex-col gap-2 p-0">
            {list.sessions.map((session) => (
              <li
                key={session.id}
                data-testid={`user-session-${session.id}`}
                className="flex items-start justify-between gap-3"
              >
                <div className="flex flex-col">
                  <span className="font-medium">{session.clientName}</span>
                  {session.userAgent === null ? null : (
                    <span className="text-muted-fg text-sm">{session.userAgent}</span>
                  )}
                  <span className="text-muted-fg text-sm">
                    {t('core.deviceSessions.dates', {
                      signedIn: formatDate(session.createdAt),
                      lastActive: formatDate(session.lastUsedAt),
                    })}
                  </span>
                </div>
                <Button
                  variant="ghost"
                  size="sm"
                  disabled={ending.kind === 'pending'}
                  onClick={() => setEnding({ kind: 'confirm', session })}
                  testId={`user-session-sign-out-${session.id}`}
                >
                  {t('core.deviceSessions.signOut')}
                </Button>
              </li>
            ))}
          </ul>
        )}
        {asking !== null ? (
          <p data-testid="user-sessions-effect">
            {t('core.deviceSessions.signOutEffect', { name: asking.clientName })}
          </p>
        ) : null}
        {ending.kind === 'refused' ? (
          <ErrorMessage
            title={t('core.deviceSessions.signOutFailed')}
            detail={ending.detail ?? t('core.deviceSessions.unconfirmed')}
            requestId={ending.requestId}
          />
        ) : null}
      </div>
    </Dialog>
  );
}

type SignOut =
  | { readonly kind: 'confirm' }
  | { readonly kind: 'pending' }
  | { readonly kind: 'done'; readonly count: number }
  | { readonly kind: 'refused'; readonly detail: string | null; readonly requestId: string | null };

/** `grantsRevoked` of a `201` `user-sign-outs` answer, or `null` when the answer is not one. */
export function signedOutCount(answer: IssuerAnswer): number | null {
  if (answer.status !== 201 || !object(answer.body) || !object(answer.body.data)) return null;
  const data = answer.body.data;
  if (data.type !== 'user-sign-outs' || !object(data.attributes)) return null;
  const count = data.attributes.grantsRevoked;
  return typeof count === 'number' && Number.isInteger(count) && count >= 0 ? count : null;
}

export function UserSignOutEverywhereDialog({ record, close }: RecordActionProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const issuer = useIssuer();
  const [outcome, setOutcome] = useState<SignOut>({ kind: 'confirm' });
  const started = useRef(false);
  const submit = async (): Promise<void> => {
    if (started.current) return;
    started.current = true;
    setOutcome({ kind: 'pending' });
    try {
      const answer = await issuer.signOutEverywhere(record.id);
      const count = signedOutCount(answer);
      setOutcome(
        count === null
          ? { kind: 'refused', detail: firstError(answer).detail, requestId: answer.requestId }
          : { kind: 'done', count },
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
      title={t('core.signOutEverywhere.title')}
      description={t('core.signOutEverywhere.effect')}
      testId="user-sign-out-everywhere-dialog"
      footer={
        <>
          <Button variant="secondary" onClick={close} testId="user-sign-out-everywhere-close">
            {t(outcome.kind === 'confirm' ? 'core.signOutEverywhere.cancel' : 'core.signOutEverywhere.close')}
          </Button>
          {open ? (
            <Button
              variant="primary"
              disabled={outcome.kind === 'pending'}
              onClick={() => {
                void submit();
              }}
              testId="user-sign-out-everywhere-confirm"
            >
              {t(outcome.kind === 'pending' ? 'core.signOutEverywhere.pending' : 'core.signOutEverywhere.confirm')}
            </Button>
          ) : null}
        </>
      }
    >
      {outcome.kind === 'done' ? (
        <p role="status" data-testid="user-sign-out-everywhere-outcome">
          {t('core.signOutEverywhere.done', { count: outcome.count })}
        </p>
      ) : outcome.kind === 'refused' ? (
        <ErrorMessage
          title={t('core.signOutEverywhere.failed')}
          detail={outcome.detail ?? t('core.signOutEverywhere.unconfirmed')}
          requestId={outcome.requestId}
        />
      ) : (
        <p aria-live="polite" aria-busy={outcome.kind === 'pending'}>
          {outcome.kind === 'pending' ? t('core.signOutEverywhere.pending') : null}
        </p>
      )}
    </Dialog>
  );
}
