// The connected-app record actions (kn-dev spec p5/08 C26), on a `connected-apps` item, through
// the issuer's explicit commands (`useIssuer`: kn-identity's JSON:API routes on the issuer base,
// C6, C7, C20, C21). `core.connected-apps.secrets` lists the app's secrets, mints one on the
// admin's submit and deletes one after a confirm. A minted secret lives only in `SecretsDialog`'s
// own React state (spec p2/41 R17: no query cache entry, event payload, bindable output, context
// value, web storage or log); closing or unmounting the dialog discards it, and a new create clears
// it first. `core.connected-apps.grants` lists the app's grants, newest first, a cursor page at a
// time, filters the active ones and revokes one after a confirm. kn-identity stays the authority:
// a refusal is shown as its code's message, else as the server's detail.
import type { RecordActionProps } from '@kn/blocks';
import { type IssuerAnswer, useIssuer, useMessages } from '@kn/shell-api/setup';
import {
  Badge,
  Button,
  Dialog,
  EmptyState,
  ErrorMessage,
  Field,
  Icon,
  Input,
  Label,
  Skeleton,
  Switch,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  toast,
  useT,
} from '@kn/ui';
import { useInfiniteQuery, useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useState } from 'react';
import { SETUP_MESSAGES } from '../i18n.ts';

const SECRETS = 'connected-app-secrets';
const GRANTS = 'connected-app-grants';

/** The refusal codes whose message the dialogs show instead of the server's detail. */
const REFUSAL_MESSAGES: Readonly<Record<string, string>> = {
  SECRET_LIMIT_REACHED: 'core.connectedApps.secretLimit',
  PUBLIC_CLIENT: 'core.connectedApps.publicClient',
  CONSENT_EXCEEDS_CALLER: 'core.connectedApps.consentExceedsCaller',
};

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null;
const text = (value: unknown): string => (typeof value === 'string' ? value : '');
const optionalText = (value: unknown): string | null => (typeof value === 'string' && value !== '' ? value : null);

/** A refused answer: its first error's code, detail and pointer, and the request id. */
export interface Refusal {
  readonly status: number;
  readonly code: string | null;
  readonly detail: string | null;
  readonly pointer: string | null;
  readonly requestId: string | null;
}

/** The first error object of an answer that is not a success. */
export function refusalOf(answer: IssuerAnswer): Refusal {
  const body = isObject(answer.body) ? answer.body : {};
  const first = Array.isArray(body.errors) && isObject(body.errors[0]) ? body.errors[0] : {};
  const source = isObject(first.source) ? first.source : {};
  return {
    status: answer.status,
    code: optionalText(first.code),
    detail: optionalText(first.detail) ?? optionalText(first.title),
    pointer: optionalText(source.pointer),
    requestId: answer.requestId,
  };
}

class RefusedError extends Error {
  constructor(readonly refusal: Refusal) {
    super(refusal.detail ?? `HTTP ${refusal.status}`);
  }
}

/** The answer's `data` array, or throws its refusal. */
function resources(answer: IssuerAnswer): readonly Readonly<Record<string, unknown>>[] {
  if (answer.status !== 200) {
    throw new RefusedError(refusalOf(answer));
  }
  const body = isObject(answer.body) ? answer.body : {};
  return Array.isArray(body.data) ? body.data.filter(isObject) : [];
}

const attributesOf = (resource: Readonly<Record<string, unknown>>): Readonly<Record<string, unknown>> =>
  isObject(resource.attributes) ? resource.attributes : {};

export interface AppSecret {
  readonly id: string;
  readonly hint: string;
  readonly createdAt: string;
  readonly expiresAt: string | null;
  readonly lastUsedAt: string | null;
}

/** A listed secret: only what C7 answers, never a secret's value. */
export function toSecret(resource: Readonly<Record<string, unknown>>): AppSecret {
  const attributes = attributesOf(resource);
  return {
    id: text(resource.id),
    hint: text(attributes.hint),
    createdAt: text(attributes.createdAt),
    expiresAt: optionalText(attributes.expiresAt),
    lastUsedAt: optionalText(attributes.lastUsedAt),
  };
}

export interface AppGrant {
  readonly id: string;
  readonly grantType: string;
  readonly scope: readonly string[];
  readonly createdAt: string;
  readonly lastIssuedAt: string | null;
  readonly expiresAt: string | null;
  readonly revokedAt: string | null;
  readonly revokeReason: string | null;
  readonly user: string | null;
}

export function toGrant(resource: Readonly<Record<string, unknown>>): AppGrant {
  const attributes = attributesOf(resource);
  const relationships = isObject(resource.relationships) ? resource.relationships : {};
  const user = isObject(relationships.user) && isObject(relationships.user.data) ? relationships.user.data : {};
  return {
    id: text(resource.id),
    grantType: text(attributes.grantType),
    scope: Array.isArray(attributes.scope)
      ? attributes.scope.filter((item): item is string => typeof item === 'string')
      : [],
    createdAt: text(attributes.createdAt),
    lastIssuedAt: optionalText(attributes.lastIssuedAt),
    expiresAt: optionalText(attributes.expiresAt),
    revokedAt: optionalText(attributes.revokedAt),
    revokeReason: optionalText(attributes.revokeReason),
    user: optionalText(user.id),
  };
}

/** The `page[after]` cursor of an answer's `links.next`, or undefined on the last page. */
export function nextCursor(answer: IssuerAnswer): string | undefined {
  const body = isObject(answer.body) ? answer.body : {};
  const next = isObject(body.links) ? optionalText(body.links.next) : null;
  if (next === null) {
    return undefined;
  }
  try {
    return new URL(next, 'http://issuer.invalid').searchParams.get('page[after]') ?? undefined;
  } catch {
    return undefined;
  }
}

function formatDate(value: string | null): string {
  if (value === null || value === '') {
    return '';
  }
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(date);
}

const past = (value: string | null): boolean => value !== null && new Date(value).getTime() <= Date.now();

interface Failure {
  readonly detail: string;
  readonly requestId: string | null;
}

/** The message a refusal shows: its code's copy, else the server's detail, else `fallback`. */
function useFailureOf(): (error: unknown, fallback: string) => Failure {
  const t = useT();
  return (error, fallback) => {
    if (error instanceof RefusedError) {
      const key = error.refusal.code === null ? undefined : REFUSAL_MESSAGES[error.refusal.code];
      return {
        detail: key === undefined ? (error.refusal.detail ?? fallback) : t(key),
        requestId: error.refusal.requestId,
      };
    }
    return { detail: fallback, requestId: null };
  };
}

/** Throws the answer's refusal unless its status is `expected`. */
function expect(answer: IssuerAnswer, expected: number): IssuerAnswer {
  if (answer.status !== expected) {
    throw new RefusedError(refusalOf(answer));
  }
  return answer;
}

/** `core.connected-apps.secrets`: the app's secrets in a dialog over the item. */
export function ConnectedAppSecretsDialog({ record, close }: RecordActionProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const issuer = useIssuer();
  const queryClient = useQueryClient();
  const failureOf = useFailureOf();
  const app = record.id;
  const key = [SECRETS, app] as const;
  const secrets = useQuery({
    queryKey: key,
    queryFn: async () => resources(await issuer.listConnectedAppSecrets(app)).map(toSecret),
  });
  const [creating, setCreating] = useState(false);
  const [expiresOn, setExpiresOn] = useState('');
  const [expiryError, setExpiryError] = useState<string | undefined>(undefined);
  const [failure, setFailure] = useState<Failure | null>(null);
  const [busy, setBusy] = useState(false);
  // The minted secret: here only, until the dialog closes or another create starts.
  const [minted, setMinted] = useState<string | null>(null);
  const [deleting, setDeleting] = useState<string | null>(null);

  async function create(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    setFailure(null);
    setExpiryError(undefined);
    let expiresAt: string | null = null;
    if (expiresOn !== '') {
      const date = new Date(`${expiresOn}T23:59:59`);
      if (Number.isNaN(date.getTime())) {
        setExpiryError(t('core.connectedApps.expiryInvalid'));
        return;
      }
      expiresAt = date.toISOString();
    }
    setBusy(true);
    try {
      const answer = expect(await issuer.mintConnectedAppSecret(app, expiresAt), 201);
      const body = isObject(answer.body) ? answer.body : {};
      const secret = isObject(body.data) ? attributesOf(body.data).secret : undefined;
      setCreating(false);
      setExpiresOn('');
      setMinted(typeof secret === 'string' && secret !== '' ? secret : null);
      await queryClient.invalidateQueries({ queryKey: key });
    } catch (error) {
      if (error instanceof RefusedError && error.refusal.pointer === '/data/attributes/expiresAt') {
        setExpiryError(error.refusal.detail ?? t('core.connectedApps.expiryInvalid'));
      } else {
        setFailure(failureOf(error, t('core.connectedApps.createFailed')));
      }
    } finally {
      setBusy(false);
    }
  }

  async function remove(secret: AppSecret): Promise<void> {
    setFailure(null);
    setBusy(true);
    try {
      expect(await issuer.deleteConnectedAppSecret(secret.id), 204);
      await queryClient.invalidateQueries({ queryKey: key });
    } catch (error) {
      setFailure(failureOf(error, t('core.connectedApps.deleteFailed')));
    } finally {
      setDeleting(null);
      setBusy(false);
    }
  }

  const copy = (value: string): void => {
    void navigator.clipboard?.writeText(value).then(
      () => toast(t('core.connectedApps.copied'), 'success'),
      () => toast(t('core.connectedApps.copyFailed'), 'danger'),
    );
  };

  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) {
          close();
        }
      }}
      title={t('core.connectedApps.secretsTitle')}
      description={t('core.connectedApps.secretsDescription')}
      testId="connected-app-secrets-dialog"
      className="max-w-3xl"
      footer={
        <Button variant="secondary" onClick={close} testId="connected-app-secrets-close">
          {t('core.connectedApps.done')}
        </Button>
      }
    >
      <div className="flex flex-col gap-4">
        {failure === null ? null : (
          <ErrorMessage
            title={t('core.connectedApps.failed')}
            detail={failure.detail}
            requestId={failure.requestId}
            testId="connected-app-secrets-error"
          />
        )}
        {minted === null ? null : (
          <div
            className="flex flex-col gap-2 rounded-md border border-border p-3"
            data-testid="connected-app-secret-created"
          >
            <p className="text-sm">{t('core.connectedApps.copyNow')}</p>
            <Input
              readOnly
              aria-label={t('core.connectedApps.secret')}
              testId="connected-app-secret-value"
              value={minted}
              className="font-mono"
              onFocus={(event) => event.target.select()}
            />
            <div>
              <Button variant="secondary" size="sm" onClick={() => copy(minted)} testId="connected-app-secret-copy">
                <Icon name="copy" />
                {t('core.connectedApps.copy')}
              </Button>
            </div>
          </div>
        )}
        {secrets.isPending ? (
          <div aria-busy="true">
            <Skeleton className="h-16 w-full" />
          </div>
        ) : secrets.isError ? (
          <ErrorMessage
            title={t('core.connectedApps.secretsLoadFailed')}
            detail={failureOf(secrets.error, '').detail || null}
            requestId={failureOf(secrets.error, '').requestId}
          />
        ) : secrets.data.length === 0 ? (
          <EmptyState
            title={t('core.connectedApps.secretsEmpty')}
            icon="key-round"
            testId="connected-app-secrets-empty"
          />
        ) : (
          <Table testId="connected-app-secrets-table">
            <TableHead>
              <TableRow>
                <TableHeaderCell scope="col">{t('core.connectedApps.hint')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.created')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.expires')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.lastUsed')}</TableHeaderCell>
                <TableHeaderCell scope="col">
                  <span className="sr-only">{t('core.connectedApps.actions')}</span>
                </TableHeaderCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {secrets.data.map((secret) => (
                <TableRow key={secret.id} testId={`connected-app-secret-row-${secret.id}`}>
                  <TableCell className="font-mono">{`…${secret.hint}`}</TableCell>
                  <TableCell>{formatDate(secret.createdAt)}</TableCell>
                  <TableCell>
                    {formatDate(secret.expiresAt)}{' '}
                    {past(secret.expiresAt) ? <Badge tone="warning">{t('core.connectedApps.expired')}</Badge> : null}
                  </TableCell>
                  <TableCell>
                    {secret.lastUsedAt === null ? t('core.connectedApps.never') : formatDate(secret.lastUsedAt)}
                  </TableCell>
                  <TableCell>
                    {deleting === secret.id ? (
                      <Button
                        variant="danger"
                        size="sm"
                        disabled={busy}
                        onClick={() => void remove(secret)}
                        testId="connected-app-secret-delete-confirm"
                      >
                        {t('core.connectedApps.confirmDelete')}
                      </Button>
                    ) : (
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => setDeleting(secret.id)}
                        testId={`connected-app-secret-delete-${secret.id}`}
                      >
                        {t('core.connectedApps.delete')}
                      </Button>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
        {creating ? (
          <form noValidate onSubmit={(event) => void create(event)} className="flex flex-col gap-3">
            <Field
              id="connected-app-secret-expiry"
              label={t('core.connectedApps.expiresOn')}
              description={t('core.connectedApps.expiresOnHint')}
              error={expiryError}
            >
              {(aria) => (
                <Input
                  {...aria}
                  type="date"
                  testId="connected-app-secret-expiry"
                  value={expiresOn}
                  onChange={(event) => setExpiresOn(event.target.value)}
                />
              )}
            </Field>
            <div>
              <Button
                type="submit"
                disabled={busy}
                aria-busy={busy || undefined}
                testId="connected-app-secret-create-submit"
              >
                {t('core.connectedApps.createSubmit')}
              </Button>
            </div>
          </form>
        ) : (
          <div>
            <Button
              variant="secondary"
              onClick={() => {
                setMinted(null);
                setFailure(null);
                setCreating(true);
              }}
              testId="connected-app-secret-create"
            >
              <Icon name="plus" />
              {t('core.connectedApps.create')}
            </Button>
          </div>
        )}
      </div>
    </Dialog>
  );
}

/** `core.connected-apps.grants`: the app's grants in a dialog over the item. */
export function ConnectedAppGrantsDialog({ record, close }: RecordActionProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const issuer = useIssuer();
  const queryClient = useQueryClient();
  const failureOf = useFailureOf();
  const app = record.id;
  const [active, setActive] = useState(false);
  const key = [GRANTS, app, active] as const;
  const grants = useInfiniteQuery({
    queryKey: key,
    initialPageParam: undefined as string | undefined,
    queryFn: async ({ pageParam }) => {
      const answer = await issuer.listConnectedAppGrants(app, { active, after: pageParam });
      return { grants: resources(answer).map(toGrant), next: nextCursor(answer) };
    },
    getNextPageParam: (page) => page.next,
  });
  const [failure, setFailure] = useState<Failure | null>(null);
  const [busy, setBusy] = useState(false);
  const [revoking, setRevoking] = useState<string | null>(null);

  async function revoke(grant: AppGrant): Promise<void> {
    setFailure(null);
    setBusy(true);
    try {
      expect(await issuer.revokeConnectedAppGrant(grant.id), 204);
      await queryClient.invalidateQueries({ queryKey: [GRANTS, app] });
    } catch (error) {
      setFailure(failureOf(error, t('core.connectedApps.revokeFailed')));
    } finally {
      setRevoking(null);
      setBusy(false);
    }
  }

  const rows = grants.data?.pages.flatMap((page) => page.grants) ?? [];
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) {
          close();
        }
      }}
      title={t('core.connectedApps.grantsTitle')}
      description={t('core.connectedApps.grantsDescription')}
      testId="connected-app-grants-dialog"
      className="max-w-5xl"
      footer={
        <Button variant="secondary" onClick={close} testId="connected-app-grants-close">
          {t('core.connectedApps.done')}
        </Button>
      }
    >
      <div className="flex flex-col gap-4">
        <div className="flex items-center gap-2">
          <Switch
            id="connected-app-grants-active"
            checked={active}
            onCheckedChange={(checked) => {
              setRevoking(null);
              setActive(checked);
            }}
            testId="connected-app-grants-active"
          />
          <Label htmlFor="connected-app-grants-active">{t('core.connectedApps.activeOnly')}</Label>
        </div>
        {failure === null ? null : (
          <ErrorMessage
            title={t('core.connectedApps.failed')}
            detail={failure.detail}
            requestId={failure.requestId}
            testId="connected-app-grants-error"
          />
        )}
        {grants.isPending ? (
          <div aria-busy="true">
            <Skeleton className="h-16 w-full" />
          </div>
        ) : grants.isError ? (
          <ErrorMessage
            title={t('core.connectedApps.grantsLoadFailed')}
            detail={failureOf(grants.error, '').detail || null}
            requestId={failureOf(grants.error, '').requestId}
          />
        ) : rows.length === 0 ? (
          <EmptyState title={t('core.connectedApps.grantsEmpty')} icon="shield" testId="connected-app-grants-empty" />
        ) : (
          <Table testId="connected-app-grants-table">
            <TableHead>
              <TableRow>
                <TableHeaderCell scope="col">{t('core.connectedApps.grantType')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.scope')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.user')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.created')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.lastIssued')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.expires')}</TableHeaderCell>
                <TableHeaderCell scope="col">{t('core.connectedApps.revoked')}</TableHeaderCell>
                <TableHeaderCell scope="col">
                  <span className="sr-only">{t('core.connectedApps.actions')}</span>
                </TableHeaderCell>
              </TableRow>
            </TableHead>
            <TableBody>
              {rows.map((grant) => (
                <TableRow key={grant.id} testId={`connected-app-grant-row-${grant.id}`}>
                  <TableCell className="font-mono">{grant.grantType}</TableCell>
                  <TableCell>{grant.scope.join(' ')}</TableCell>
                  <TableCell className="font-mono">{grant.user ?? ''}</TableCell>
                  <TableCell>{formatDate(grant.createdAt)}</TableCell>
                  <TableCell>
                    {grant.lastIssuedAt === null ? t('core.connectedApps.never') : formatDate(grant.lastIssuedAt)}
                  </TableCell>
                  <TableCell>
                    {formatDate(grant.expiresAt)}{' '}
                    {grant.revokedAt === null && past(grant.expiresAt) ? (
                      <Badge tone="warning">{t('core.connectedApps.expired')}</Badge>
                    ) : null}
                  </TableCell>
                  <TableCell>
                    {grant.revokedAt === null
                      ? ''
                      : `${formatDate(grant.revokedAt)}${grant.revokeReason === null ? '' : ` (${grant.revokeReason})`}`}
                  </TableCell>
                  <TableCell>
                    {grant.revokedAt !== null ? null : revoking === grant.id ? (
                      <Button
                        variant="danger"
                        size="sm"
                        disabled={busy}
                        onClick={() => void revoke(grant)}
                        testId="connected-app-grant-revoke-confirm"
                      >
                        {t('core.connectedApps.confirmRevoke')}
                      </Button>
                    ) : (
                      <Button
                        variant="ghost"
                        size="sm"
                        onClick={() => setRevoking(grant.id)}
                        testId={`connected-app-grant-revoke-${grant.id}`}
                      >
                        {t('core.connectedApps.revoke')}
                      </Button>
                    )}
                  </TableCell>
                </TableRow>
              ))}
            </TableBody>
          </Table>
        )}
        {grants.hasNextPage ? (
          <div>
            <Button
              variant="secondary"
              disabled={grants.isFetchingNextPage}
              aria-busy={grants.isFetchingNextPage || undefined}
              onClick={() => void grants.fetchNextPage()}
              testId="connected-app-grants-more"
            >
              {t('core.connectedApps.more')}
            </Button>
          </div>
        ) : null}
      </div>
    </Dialog>
  );
}
