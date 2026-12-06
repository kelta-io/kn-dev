// The caller's device sessions (`shell.device-sessions`, route `core.account.devices`; kn-dev spec
// p8/03 R48) and the device approval form (`shell.device-approval`, route
// `core.account.devices.approve`, R49). Security path (`.github/security-paths.yaml`): the page
// ends refresh families.
//
// The list reads `GET {issuer}/device-sessions` (every `links.next` page, R21) through the issuer
// client: each row is one first-party refresh family with its client's name, a platform read from
// the signing-in `userAgent` (the raw string on hover), "Signed in", "Last active" and "This
// device" for `current`. "Sign out" ends one family after a confirmation (`DELETE`, R22); ending
// the `current` row signs the shell out, since its own refresh token is now `invalid_grant`.
// "Sign out everywhere else" posts `{issuer}/user-sign-outs` for the caller (R23), which keeps the
// current grant. The approval form posts `{issuer}/device-approvals` (R17) with the code from
// `?code=` or typed; there is no lookup of a code before the decision, so the client's name shows in
// the outcome. Messages are `shell.account.devices.*`, in this lazy chunk.
import {
  AlertDialog,
  Badge,
  Button,
  EmptyState,
  ErrorMessage,
  Field,
  Input,
  type Messages,
  Page,
  PageHeader,
  Skeleton,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  toast,
  useT,
} from '@kn/ui';
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useState } from 'react';
import { useSearchParams } from 'react-router';
import type { IssuerAnswer } from '../auth/issuerClient.ts';
import { useShell } from '../shell/context.tsx';
import { nextCursor } from './AppConsents.tsx';

/** This page's messages: in its lazy chunk, added to the app's catalog when the page renders. */
export const DEVICE_SESSION_MESSAGES = {
  'shell.account.devices.title': 'Devices',
  'shell.account.devices.description':
    'Where you are signed in. Sign out of a device you no longer use or no longer have.',
  'shell.account.devices.loadFailed': 'Your devices could not be loaded',
  'shell.account.devices.empty': 'You are not signed in on any device.',
  'shell.account.devices.device': 'Device',
  'shell.account.devices.app': 'App',
  'shell.account.devices.signedIn': 'Signed in',
  'shell.account.devices.lastActive': 'Last active',
  'shell.account.devices.actions': 'Actions',
  'shell.account.devices.current': 'This device',
  'shell.account.devices.platform': '{app} on {os}',
  'shell.account.devices.unknown': 'Unknown device',
  'shell.account.devices.signOut': 'Sign out',
  'shell.account.devices.signOutTitle': 'Sign out of {name}?',
  'shell.account.devices.signOutDescription':
    'That device is signed out at once and must sign in again to use your account.',
  'shell.account.devices.signOutCurrentDescription': 'This is the device you are using: you are signed out here.',
  'shell.account.devices.signedOut': 'Signed out',
  'shell.account.devices.signOutFailed': 'The device was not signed out. Try again.',
  'shell.account.devices.everywhere': 'Sign out everywhere else',
  'shell.account.devices.everywhereTitle': 'Sign out of every other device?',
  'shell.account.devices.everywhereDescription':
    'Every device and app but this one is signed out at once and must sign in again.',
  'shell.account.devices.everywhereDone': 'Signed out of {count} other sessions',
  'shell.account.devices.everywhereFailed': 'Your other devices were not signed out. Try again.',
  'shell.account.devices.approve.title': 'Approve a device',
  'shell.account.devices.approve.description': 'Enter the code a device shows to let it sign in to your account.',
  'shell.account.devices.approve.warning':
    'Only approve a device you are holding. Someone who sent you this code would get access to your account.',
  'shell.account.devices.approve.code': 'Code',
  'shell.account.devices.approve.approve': 'Approve',
  'shell.account.devices.approve.deny': 'Deny',
  'shell.account.devices.approve.approved': '{name} is signed in to your account.',
  'shell.account.devices.approve.denied': '{name} was not signed in.',
  'shell.account.devices.approve.unknown': 'This code is unknown or has expired. Ask the device for a new one.',
  'shell.account.devices.approve.invalid': 'Enter the 8 letters the device shows.',
  'shell.account.devices.approve.failed': 'The decision was not saved. Try again.',
} as const satisfies Messages;

/** At most this many pages are read (25 each). */
const MAX_PAGES = 20;
const OWN_SESSIONS = ['device-sessions', 'me'] as const;

export interface DeviceSession {
  readonly id: string;
  readonly clientName: string;
  readonly userAgent: string | null;
  readonly createdAt: string;
  readonly lastUsedAt: string;
  readonly current: boolean;
}

interface Resource {
  readonly id?: unknown;
  readonly attributes?: Record<string, unknown>;
}

const text = (value: unknown): string => (typeof value === 'string' ? value : '');

/** One `device-sessions` resource, or null for a malformed one. */
export function toDeviceSession(resource: Resource): DeviceSession | null {
  const attributes = resource.attributes ?? {};
  if (typeof resource.id !== 'string') {
    return null;
  }
  const name = text(attributes.clientName) || text(attributes.clientId);
  return {
    id: resource.id,
    clientName: name,
    userAgent: typeof attributes.userAgent === 'string' && attributes.userAgent !== '' ? attributes.userAgent : null,
    createdAt: text(attributes.createdAt),
    lastUsedAt: text(attributes.lastUsedAt),
    current: attributes.current === true,
  };
}

/** The app (or browser) and the OS a `User-Agent` names, or null when it names neither. */
export function describePlatform(userAgent: string | null): { readonly app: string; readonly os: string } | null {
  if (userAgent === null) {
    return null;
  }
  const os = osOf(userAgent);
  if (!userAgent.startsWith('Mozilla/')) {
    // A native app's own product token, `Kelta Watch/1.0 (watchOS 26)`.
    const app = userAgent.split('/')[0]?.trim() ?? '';
    return app === '' || os === null ? null : { app, os };
  }
  const browser = browserOf(userAgent);
  return browser === null || os === null ? null : { app: browser, os };
}

function browserOf(ua: string): string | null {
  if (ua.includes('Edg/')) return 'Edge';
  if (ua.includes('Firefox/') || ua.includes('FxiOS/')) return 'Firefox';
  if (ua.includes('Chrome/') || ua.includes('CriOS/')) return 'Chrome';
  if (ua.includes('Safari/')) return 'Safari';
  return null;
}

function osOf(ua: string): string | null {
  const named = /\b(iOS|iPadOS|watchOS|visionOS|macOS|Android|Windows|Linux)\b/.exec(ua);
  if (ua.includes('iPhone')) return 'iOS';
  if (ua.includes('iPad')) return 'iPadOS';
  if (ua.includes('Android')) return 'Android';
  if (ua.includes('CrOS')) return 'ChromeOS';
  if (ua.includes('Mac OS X')) return 'macOS';
  if (ua.includes('Windows')) return 'Windows';
  return named?.[1] ?? null;
}

/** The first error's `detail` of a refused request, else null. */
function detailOf(answer: IssuerAnswer): string | null {
  const errors = (answer.body as { errors?: unknown } | undefined)?.errors;
  const first: unknown = Array.isArray(errors) ? errors[0] : undefined;
  const detail = typeof first === 'object' && first !== null ? (first as { detail?: unknown }).detail : undefined;
  return typeof detail === 'string' && detail !== '' ? detail : null;
}

class LoadError extends Error {
  constructor(
    readonly detail: string | null,
    readonly requestId: string | null,
  ) {
    super('device sessions');
  }
}

function formatDate(value: string): string {
  const date = new Date(value);
  return value === '' || Number.isNaN(date.getTime())
    ? value
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
}

export function DeviceSessions(): ReactNode {
  const { issuer, addMessages, principal, signOut } = useShell();
  addMessages(DEVICE_SESSION_MESSAGES);
  const t = useT();
  const queryClient = useQueryClient();
  const sessions = useQuery({
    queryKey: OWN_SESSIONS,
    queryFn: async (): Promise<DeviceSession[]> => {
      const all: DeviceSession[] = [];
      let after: string | undefined;
      for (let page = 0; page < MAX_PAGES; page += 1) {
        const answer = await issuer.listDeviceSessions(undefined, after);
        if (answer.status !== 200) {
          throw new LoadError(detailOf(answer), answer.requestId);
        }
        const data = (answer.body as { data?: unknown } | undefined)?.data;
        for (const resource of Array.isArray(data) ? data : []) {
          const session = toDeviceSession(resource as Resource);
          if (session !== null) {
            all.push(session);
          }
        }
        after = nextCursor(answer.body);
        if (after === undefined) {
          break;
        }
      }
      return all;
    },
  });
  const [ending, setEnding] = useState<DeviceSession | null>(null);
  const [everywhere, setEverywhere] = useState(false);
  const [busy, setBusy] = useState(false);

  async function end(session: DeviceSession): Promise<void> {
    setBusy(true);
    try {
      const answer = await issuer.deleteDeviceSession(session.id);
      // A 404 is a sign-out another tab made: the list is re-read either way.
      if (answer.status === 204 || answer.status === 404) {
        setEnding(null);
        if (session.current) {
          signOut();
          return;
        }
        toast(t('shell.account.devices.signedOut'), 'success');
      } else {
        toast(detailOf(answer) ?? t('shell.account.devices.signOutFailed'), 'danger');
      }
      await queryClient.invalidateQueries({ queryKey: OWN_SESSIONS });
    } catch {
      toast(t('shell.account.devices.signOutFailed'), 'danger');
    } finally {
      setBusy(false);
    }
  }

  async function endEverywhereElse(userId: string): Promise<void> {
    setBusy(true);
    try {
      const answer = await issuer.signOutEverywhere(userId, false);
      if (answer.status === 201) {
        setEverywhere(false);
        const attributes = (answer.body as { data?: { attributes?: Record<string, unknown> } } | undefined)?.data
          ?.attributes;
        const count = typeof attributes?.grantsRevoked === 'number' ? attributes.grantsRevoked : 0;
        toast(t('shell.account.devices.everywhereDone', { count }), 'success');
      } else {
        toast(detailOf(answer) ?? t('shell.account.devices.everywhereFailed'), 'danger');
      }
      await queryClient.invalidateQueries({ queryKey: OWN_SESSIONS });
    } catch {
      toast(t('shell.account.devices.everywhereFailed'), 'danger');
    } finally {
      setBusy(false);
    }
  }

  const failure = sessions.error instanceof LoadError ? sessions.error : null;
  const userId = principal.userId;
  const others = sessions.data?.some((session) => !session.current) ?? false;
  return (
    <Page testId="device-sessions-page">
      <PageHeader
        title={t('shell.account.devices.title')}
        description={t('shell.account.devices.description')}
        actions={
          userId !== null && others ? (
            <Button variant="secondary" onClick={() => setEverywhere(true)} testId="device-sessions-everywhere">
              {t('shell.account.devices.everywhere')}
            </Button>
          ) : undefined
        }
      />
      {sessions.isPending ? (
        <div aria-busy="true">
          <Skeleton className="h-24 w-full" />
        </div>
      ) : sessions.isError ? (
        <ErrorMessage
          title={t('shell.account.devices.loadFailed')}
          detail={failure?.detail ?? null}
          requestId={failure?.requestId ?? null}
          testId="device-sessions-error"
        />
      ) : sessions.data.length === 0 ? (
        <EmptyState title={t('shell.account.devices.empty')} icon="key-round" testId="device-sessions-empty" />
      ) : (
        <Table testId="device-sessions-table">
          <TableHead>
            <TableRow>
              <TableHeaderCell scope="col">{t('shell.account.devices.device')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.account.devices.app')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.account.devices.signedIn')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.account.devices.lastActive')}</TableHeaderCell>
              <TableHeaderCell scope="col">
                <span className="sr-only">{t('shell.account.devices.actions')}</span>
              </TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {sessions.data.map((session) => {
              const platform = describePlatform(session.userAgent);
              return (
                <TableRow key={session.id} testId={`device-session-row-${session.id}`}>
                  <TableCell>
                    <span title={session.userAgent ?? undefined} data-testid={`device-session-platform-${session.id}`}>
                      {platform === null
                        ? (session.userAgent ?? t('shell.account.devices.unknown'))
                        : t('shell.account.devices.platform', platform)}
                    </span>
                    {session.current ? (
                      <Badge tone="primary" className="ml-2" testId={`device-session-current-${session.id}`}>
                        {t('shell.account.devices.current')}
                      </Badge>
                    ) : null}
                  </TableCell>
                  <TableCell>{session.clientName}</TableCell>
                  <TableCell>{formatDate(session.createdAt)}</TableCell>
                  <TableCell>{formatDate(session.lastUsedAt)}</TableCell>
                  <TableCell>
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => setEnding(session)}
                      testId={`device-session-sign-out-${session.id}`}
                    >
                      {t('shell.account.devices.signOut')}
                    </Button>
                  </TableCell>
                </TableRow>
              );
            })}
          </TableBody>
        </Table>
      )}
      <AlertDialog
        open={ending !== null}
        onOpenChange={(open) => {
          if (!open) {
            setEnding(null);
          }
        }}
        title={t('shell.account.devices.signOutTitle', { name: ending?.clientName ?? '' })}
        description={t(
          ending?.current === true
            ? 'shell.account.devices.signOutCurrentDescription'
            : 'shell.account.devices.signOutDescription',
        )}
        confirmLabel={t('shell.account.devices.signOut')}
        tone="danger"
        busy={busy}
        confirmTestId="device-session-sign-out-confirm"
        onConfirm={() => {
          if (ending !== null) {
            void end(ending);
          }
        }}
      />
      <AlertDialog
        open={everywhere}
        onOpenChange={setEverywhere}
        title={t('shell.account.devices.everywhereTitle')}
        description={t('shell.account.devices.everywhereDescription')}
        confirmLabel={t('shell.account.devices.everywhere')}
        tone="danger"
        busy={busy}
        confirmTestId="device-sessions-everywhere-confirm"
        onConfirm={() => {
          if (userId !== null) {
            void endEverywhereElse(userId);
          }
        }}
      />
    </Page>
  );
}

/** RFC 8628 §6.1's code, normalized as the issuer does: the base-20 letters, upper case, no dash. */
export function normalizeUserCode(value: string): string {
  return value.toUpperCase().replace(/[^A-Z]/g, '');
}

const USER_CODE = /^[BCDFGHJKLMNPQRSTVWXZ]{8}$/;

type Decision =
  | { readonly kind: 'idle' }
  | { readonly kind: 'pending' }
  | { readonly kind: 'decided'; readonly decision: 'approve' | 'deny'; readonly name: string }
  | { readonly kind: 'refused'; readonly message: string; readonly requestId: string | null };

export function DeviceApproval(): ReactNode {
  const { issuer, addMessages } = useShell();
  addMessages(DEVICE_SESSION_MESSAGES);
  const t = useT();
  const [params] = useSearchParams();
  const [code, setCode] = useState(() => params.get('code') ?? '');
  const [invalid, setInvalid] = useState(false);
  const [decision, setDecision] = useState<Decision>({ kind: 'idle' });

  async function decide(event: FormEvent | null, choice: 'approve' | 'deny'): Promise<void> {
    event?.preventDefault();
    const normalized = normalizeUserCode(code);
    if (!USER_CODE.test(normalized)) {
      setInvalid(true);
      return;
    }
    setInvalid(false);
    setDecision({ kind: 'pending' });
    try {
      const answer = await issuer.decideDevice(`${normalized.slice(0, 4)}-${normalized.slice(4)}`, choice);
      if (answer.status === 201) {
        const attributes = (answer.body as { data?: { attributes?: Record<string, unknown> } } | undefined)?.data
          ?.attributes;
        setDecision({ kind: 'decided', decision: choice, name: text(attributes?.clientName) });
      } else if (answer.status === 404) {
        setDecision({ kind: 'refused', message: t('shell.account.devices.approve.unknown'), requestId: null });
      } else {
        setDecision({
          kind: 'refused',
          message: detailOf(answer) ?? t('shell.account.devices.approve.failed'),
          requestId: answer.requestId,
        });
      }
    } catch {
      setDecision({ kind: 'refused', message: t('shell.account.devices.approve.failed'), requestId: null });
    }
  }

  const pending = decision.kind === 'pending';
  return (
    <Page testId="device-approval-page">
      <PageHeader
        title={t('shell.account.devices.approve.title')}
        description={t('shell.account.devices.approve.description')}
      />
      {decision.kind === 'decided' ? (
        <p role="status" data-testid="device-approval-outcome" className="text-sm">
          {t(
            decision.decision === 'approve'
              ? 'shell.account.devices.approve.approved'
              : 'shell.account.devices.approve.denied',
            { name: decision.name },
          )}
        </p>
      ) : (
        <form noValidate onSubmit={(event) => void decide(event, 'approve')} className="flex max-w-md flex-col gap-4">
          <p data-testid="device-approval-warning" className="text-warning text-sm">
            {t('shell.account.devices.approve.warning')}
          </p>
          {decision.kind === 'refused' ? (
            <ErrorMessage
              title={t('shell.account.devices.approve.failed')}
              detail={decision.message}
              requestId={decision.requestId}
              testId="device-approval-error"
            />
          ) : null}
          <Field
            id="device-approval-code"
            label={t('shell.account.devices.approve.code')}
            error={invalid ? t('shell.account.devices.approve.invalid') : undefined}
            required
          >
            {(aria) => (
              <Input
                {...aria}
                name="code"
                autoComplete="one-time-code"
                autoCapitalize="characters"
                spellCheck={false}
                testId="device-approval-code"
                value={code}
                onChange={(event) => setCode(event.target.value)}
              />
            )}
          </Field>
          <div className="flex gap-2">
            <Button type="submit" disabled={pending} aria-busy={pending || undefined} testId="device-approval-approve">
              {t('shell.account.devices.approve.approve')}
            </Button>
            <Button
              variant="secondary"
              disabled={pending}
              onClick={() => void decide(null, 'deny')}
              testId="device-approval-deny"
            >
              {t('shell.account.devices.approve.deny')}
            </Button>
          </div>
        </form>
      )}
    </Page>
  );
}
