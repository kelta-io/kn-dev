// The caller's consents for third-party apps (`shell.app-consents`, route `core.account.apps`;
// kn-dev spec p5/09 C14): each app's name, the scopes as text and the approval date, through the
// issuer client's `listAppConsents` (`GET {issuer}/app-consents`, every `links.next` page), and
// Withdraw after a confirmation that says the app's sign-ins end (`withdrawAppConsent`,
// `DELETE {issuer}/app-consents/{id}`). Its messages sit in the lazy chunk, as `API_TOKEN_MESSAGES`.
// A URL client (kn-dev spec p8/07 C12: its `clientId` is the `https` URL of its metadata document)
// shows "Published by {host}" under its self-claimed name, and each resource it may act through.
import {
  AlertDialog,
  Button,
  EmptyState,
  ErrorMessage,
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
import { type ReactNode, useState } from 'react';
import type { IssuerAnswer } from '../auth/issuerClient.ts';
import { useShell } from '../shell/context.tsx';

/** This page's messages: in its lazy chunk, added to the app's catalog when the page renders. */
export const APP_CONSENT_MESSAGES = {
  'shell.appConsents.title': 'Connected apps',
  'shell.appConsents.description': 'Apps you allowed to act for you. Withdraw one to end its access.',
  'shell.appConsents.loadFailed': 'Your connected apps could not be loaded',
  'shell.appConsents.empty': 'No app has access to your account.',
  'shell.appConsents.app': 'App',
  'shell.appConsents.scopes': 'Access',
  'shell.appConsents.approved': 'Approved',
  'shell.appConsents.actions': 'Actions',
  'shell.appConsents.withdraw': 'Withdraw',
  'shell.appConsents.withdrawTitle': 'Withdraw access for {name}?',
  'shell.appConsents.withdrawDescription':
    '{name} is signed out at once and can no longer act for you. It asks again the next time you use it.',
  'shell.appConsents.withdrawFailed': 'Access was not withdrawn. Try again.',
  'shell.appConsents.withdrawn': 'Access withdrawn',
  'shell.appConsents.scope.openid': 'Confirm who you are',
  'shell.appConsents.scope.profile': 'Your name and profile',
  'shell.appConsents.scope.email': 'Your email address',
  'shell.appConsents.scope.api': 'Read and change your data',
  'shell.appConsents.publishedBy': 'Published by {host}',
  'shell.appConsents.resource': 'Act for you at {resource}',
} as const satisfies Messages;

/** The text of each scope the issuer serves; an unknown scope shows as itself. */
const SCOPE_KEYS: Readonly<Record<string, keyof typeof APP_CONSENT_MESSAGES>> = {
  openid: 'shell.appConsents.scope.openid',
  profile: 'shell.appConsents.scope.profile',
  email: 'shell.appConsents.scope.email',
  api: 'shell.appConsents.scope.api',
};

const OWN_CONSENTS = ['app-consents', 'me'] as const;
/** At most this many pages are read (25 each): far more apps than a user approves. */
const MAX_PAGES = 20;

export interface AppConsent {
  readonly id: string;
  readonly appName: string;
  readonly scopes: readonly string[];
  readonly grantedAt: string;
  /** A URL client's publisher: the host of its `clientId`; null for a connected app. */
  readonly publisher: string | null;
  readonly resources: readonly string[];
}

/** The host of a URL client's `clientId`, else null (a connected app's `kca_…` id). */
export function publisherOf(clientId: unknown): string | null {
  if (typeof clientId !== 'string' || !clientId.startsWith('https://')) {
    return null;
  }
  try {
    return new URL(clientId).host;
  } catch {
    return null;
  }
}

interface Resource {
  readonly id?: unknown;
  readonly attributes?: Record<string, unknown>;
}

/** One `app-consents` resource, or null for a malformed one. */
export function toAppConsent(resource: Resource): AppConsent | null {
  const attributes = resource.attributes ?? {};
  if (typeof resource.id !== 'string' || typeof attributes.appName !== 'string') {
    return null;
  }
  const scopes = Array.isArray(attributes.scopes) ? attributes.scopes.filter((s) => typeof s === 'string') : [];
  const resources = Array.isArray(attributes.resources)
    ? attributes.resources.filter((r) => typeof r === 'string')
    : [];
  return {
    id: resource.id,
    appName: attributes.appName,
    scopes,
    grantedAt: typeof attributes.grantedAt === 'string' ? attributes.grantedAt : '',
    publisher: publisherOf(attributes.clientId),
    resources,
  };
}

/** The `page[after]` of a document's `links.next`, or undefined on the last page. */
export function nextCursor(body: unknown): string | undefined {
  const next = (body as { links?: { next?: unknown } } | undefined)?.links?.next;
  if (typeof next !== 'string') {
    return undefined;
  }
  try {
    return new URL(next, 'https://issuer.invalid').searchParams.get('page[after]') ?? undefined;
  } catch {
    return undefined;
  }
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
    super('app consents');
  }
}

function formatDate(value: string): string {
  const date = new Date(value);
  return value === '' || Number.isNaN(date.getTime())
    ? value
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' }).format(date);
}

export function AppConsents(): ReactNode {
  const { issuer, addMessages } = useShell();
  addMessages(APP_CONSENT_MESSAGES);
  const t = useT();
  const queryClient = useQueryClient();
  const consents = useQuery({
    queryKey: OWN_CONSENTS,
    queryFn: async (): Promise<AppConsent[]> => {
      const all: AppConsent[] = [];
      let after: string | undefined;
      for (let page = 0; page < MAX_PAGES; page += 1) {
        const answer = await issuer.listAppConsents(after);
        if (answer.status !== 200) {
          throw new LoadError(detailOf(answer), answer.requestId);
        }
        const data = (answer.body as { data?: unknown } | undefined)?.data;
        for (const resource of Array.isArray(data) ? data : []) {
          const consent = toAppConsent(resource as Resource);
          if (consent !== null) {
            all.push(consent);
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
  const [withdrawing, setWithdrawing] = useState<AppConsent | null>(null);
  const [busy, setBusy] = useState(false);

  async function withdraw(consent: AppConsent): Promise<void> {
    setBusy(true);
    try {
      const answer = await issuer.withdrawAppConsent(consent.id);
      // A 404 is a withdrawal another tab made: the list is re-read either way.
      if (answer.status === 204 || answer.status === 404) {
        setWithdrawing(null);
        toast(t('shell.appConsents.withdrawn'), 'success');
      } else {
        toast(detailOf(answer) ?? t('shell.appConsents.withdrawFailed'), 'danger');
      }
      await queryClient.invalidateQueries({ queryKey: OWN_CONSENTS });
    } catch {
      toast(t('shell.appConsents.withdrawFailed'), 'danger');
    } finally {
      setBusy(false);
    }
  }

  const failure = consents.error instanceof LoadError ? consents.error : null;
  return (
    <Page testId="app-consents-page">
      <PageHeader title={t('shell.appConsents.title')} description={t('shell.appConsents.description')} />
      {consents.isPending ? (
        <div aria-busy="true">
          <Skeleton className="h-24 w-full" />
        </div>
      ) : consents.isError ? (
        <ErrorMessage
          title={t('shell.appConsents.loadFailed')}
          detail={failure?.detail ?? null}
          requestId={failure?.requestId ?? null}
          testId="app-consents-error"
        />
      ) : consents.data.length === 0 ? (
        <EmptyState title={t('shell.appConsents.empty')} icon="key-round" testId="app-consents-empty" />
      ) : (
        <Table testId="app-consents-table">
          <TableHead>
            <TableRow>
              <TableHeaderCell scope="col">{t('shell.appConsents.app')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.appConsents.scopes')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.appConsents.approved')}</TableHeaderCell>
              <TableHeaderCell scope="col">
                <span className="sr-only">{t('shell.appConsents.actions')}</span>
              </TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {consents.data.map((consent) => (
              <TableRow key={consent.id} testId={`app-consent-row-${consent.id}`}>
                <TableCell>
                  <div className="flex flex-col">
                    <span>{consent.appName}</span>
                    {consent.publisher === null ? null : (
                      <span className="text-muted-fg text-xs" data-testid={`app-consent-publisher-${consent.id}`}>
                        {t('shell.appConsents.publishedBy', { host: consent.publisher })}
                      </span>
                    )}
                  </div>
                </TableCell>
                <TableCell>
                  <ul className="flex flex-col gap-0.5">
                    {consent.scopes.map((scope) => {
                      const key = SCOPE_KEYS[scope];
                      return (
                        <li key={scope} data-scope={scope}>
                          {key === undefined ? scope : t(key)}
                        </li>
                      );
                    })}
                    {consent.resources.map((uri) => (
                      <li key={uri} data-resource={uri}>
                        {t('shell.appConsents.resource', { resource: uri })}
                      </li>
                    ))}
                  </ul>
                </TableCell>
                <TableCell>{formatDate(consent.grantedAt)}</TableCell>
                <TableCell>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setWithdrawing(consent)}
                    testId={`withdraw-app-consent-${consent.id}`}
                  >
                    {t('shell.appConsents.withdraw')}
                  </Button>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      <AlertDialog
        open={withdrawing !== null}
        onOpenChange={(open) => {
          if (!open) {
            setWithdrawing(null);
          }
        }}
        title={t('shell.appConsents.withdrawTitle', { name: withdrawing?.appName ?? '' })}
        description={t('shell.appConsents.withdrawDescription', { name: withdrawing?.appName ?? '' })}
        confirmLabel={t('shell.appConsents.withdraw')}
        tone="danger"
        busy={busy}
        confirmTestId="withdraw-app-consent-confirm"
        onConfirm={() => {
          if (withdrawing !== null) {
            void withdraw(withdrawing);
          }
        }}
      />
    </Page>
  );
}
