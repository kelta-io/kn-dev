// "API tokens" (kn-dev spec p2/01 → Shell): the block `kn.user-tokens` and the record action
// `core.users.api-tokens` on a user, for a caller with `MANAGE_USERS`. Both list the user's personal access tokens
// (`/api/admin/users/{id}/tokens`), revokes one after confirmation and creates one, whose token
// is shown once. The token lives only in `UserTokens`' own React state (spec p2/41 R17: no event
// payload, bindable output, context value, `$state` or source path, web storage, query or mutation
// cache entry, or log); closing or unmounting discards it, and a mint runs only on the user's
// submit. The expiry choices are a prop: the block's `expiryChoices`; the action, which a view
// places by key without props, offers the tenant's `pat.max-lifetime-days`. A `403` for a
// platform-admin grant holder says only a platform admin manages that user's tokens.

import type { RecordActionProps } from '@kn/blocks';
import { useBlocks } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { type ApiPath, fieldErrors, isApiError, type JsonApiResource } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import { useMessages } from '@kn/shell-api/setup';
import {
  Badge,
  Button,
  Dialog,
  EmptyState,
  ErrorMessage,
  Field,
  Icon,
  Input,
  NativeSelect,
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
import { integers } from '../blocks/pages/props.ts';
import { SETUP_MESSAGES } from '../i18n.ts';

const PERSONAL_ACCESS_TOKENS = 'personal-access-tokens';
const DAY_MS = 86_400_000;
const PLATFORM_ADMINS_DETAIL = 'Platform admins are managed by platform admins';

interface UserToken {
  readonly id: string;
  readonly name: string;
  readonly tokenPrefix: string;
  readonly expiresAt: string;
  readonly lastUsedAt: string | null;
  readonly createdAt: string;
}

const text = (value: unknown): string => (typeof value === 'string' ? value : '');

function toUserToken(resource: JsonApiResource): UserToken {
  const attributes = resource.attributes ?? {};
  return {
    id: resource.id,
    name: text(attributes.name),
    tokenPrefix: text(attributes.tokenPrefix),
    expiresAt: text(attributes.expiresAt),
    lastUsedAt: typeof attributes.lastUsedAt === 'string' ? attributes.lastUsedAt : null,
    createdAt: text(attributes.createdAt),
  };
}

function formatDate(value: string | null): string {
  if (value === null || value === '') {
    return '';
  }
  const date = new Date(value);
  return Number.isNaN(date.getTime())
    ? value
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium' }).format(date);
}

/** `true` for the admin routes' `403` on a grant holder's tokens (spec p2/01 C12). */
export function isGrantHolderRefusal(error: unknown): boolean {
  return isApiError(error) && error.status === 403 && error.detail === PLATFORM_ADMINS_DETAIL;
}

export interface UserTokensProps {
  /** The user's id. */
  readonly user: string;
  /** The expiry choices, in days, in order; the server refuses one over `pat.max-lifetime-days`. */
  readonly expiryChoices: readonly number[];
  /** The choice selected first; default the last one. */
  readonly defaultExpiry?: number | undefined;
}

/** The tokens of one user, and a create whose token shows once, here only. */
export function UserTokens({ user, expiryChoices, defaultExpiry }: UserTokensProps): ReactNode {
  useMessages(SETUP_MESSAGES);
  const t = useT();
  const api = useApi();
  const queryClient = useQueryClient();
  const base: ApiPath = `/api/admin/users/${encodeURIComponent(user)}/tokens`;
  const key = [PERSONAL_ACCESS_TOKENS, 'user', user] as const;
  const first =
    defaultExpiry !== undefined && expiryChoices.includes(defaultExpiry) ? defaultExpiry : expiryChoices.at(-1);
  const tokens = useQuery({
    queryKey: key,
    queryFn: async () => {
      const answer = await api.get<{ data?: JsonApiResource[] }>(base);
      return (answer.data.data ?? []).map(toUserToken);
    },
  });
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState('');
  const [days, setDays] = useState<number | undefined>(first);
  const [fields, setFields] = useState<{ name?: string | undefined; expiresAt?: string | undefined }>({});
  const [failure, setFailure] = useState<{ detail: string; requestId: string | null } | null>(null);
  const [busy, setBusy] = useState(false);
  // The minted token: here only, until the dialog closes.
  const [minted, setMinted] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<UserToken | null>(null);

  const refused = (error: unknown, fallback: string): void => {
    if (isGrantHolderRefusal(error)) {
      setFailure({ detail: t('core.apiTokens.grantHolder'), requestId: null });
      return;
    }
    if (isApiError(error)) {
      const { fields: byField, summary } = fieldErrors(error);
      setFields({ name: byField.name?.join(' '), expiresAt: byField.expiresAt?.join(' ') });
      const detail = summary.join(' ');
      setFailure(
        detail === '' && Object.keys(byField).length > 0
          ? null
          : { detail: detail || fallback, requestId: error.requestId },
      );
      return;
    }
    setFailure({ detail: fallback, requestId: null });
  };

  async function create(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    setFailure(null);
    if (name.trim() === '') {
      setFields({ name: t('core.apiTokens.nameRequired') });
      return;
    }
    setFields({});
    setBusy(true);
    try {
      const expiresAt = days === undefined ? null : new Date(Date.now() + days * DAY_MS).toISOString();
      const answer = await api.post<{ data?: JsonApiResource }>(base, {
        data: { type: PERSONAL_ACCESS_TOKENS, attributes: { name: name.trim(), expiresAt } },
      });
      const token = answer.data.data?.attributes?.token;
      setCreating(false);
      setName('');
      setMinted(typeof token === 'string' ? token : null);
      await queryClient.invalidateQueries({ queryKey: key });
    } catch (error) {
      refused(error, t('core.apiTokens.createFailed'));
    } finally {
      setBusy(false);
    }
  }

  async function revoke(token: UserToken): Promise<void> {
    setFailure(null);
    setBusy(true);
    try {
      await api.delete(`${base}/${encodeURIComponent(token.id)}`);
      setRevoking(null);
      await queryClient.invalidateQueries({ queryKey: key });
    } catch (error) {
      setRevoking(null);
      refused(error, t('core.apiTokens.revokeFailed'));
    } finally {
      setBusy(false);
    }
  }

  const copy = (value: string): void => {
    void navigator.clipboard?.writeText(value).then(
      () => toast(t('core.apiTokens.copied'), 'success'),
      () => toast(t('core.apiTokens.copyFailed'), 'danger'),
    );
  };

  return (
    <div className="flex flex-col gap-4">
      {failure === null ? null : (
        <ErrorMessage title={t('core.apiTokens.failed')} detail={failure.detail} requestId={failure.requestId} />
      )}
      {minted === null ? null : (
        <div className="flex flex-col gap-2 rounded-md border border-border p-3" data-testid="user-api-token-created">
          <p className="text-sm">{t('core.apiTokens.copyNow')}</p>
          <Input
            readOnly
            aria-label={t('core.apiTokens.token')}
            testId="user-api-token-value"
            value={minted}
            className="font-mono"
            onFocus={(event) => event.target.select()}
          />
          <div>
            <Button variant="secondary" size="sm" onClick={() => copy(minted)} testId="copy-user-api-token-button">
              <Icon name="copy" />
              {t('core.apiTokens.copy')}
            </Button>
          </div>
        </div>
      )}
      {tokens.isPending ? (
        <div aria-busy="true">
          <Skeleton className="h-16 w-full" />
        </div>
      ) : tokens.isError ? (
        <ErrorMessage
          title={t('core.apiTokens.loadFailed')}
          detail={isApiError(tokens.error) ? tokens.error.detail : null}
          requestId={isApiError(tokens.error) ? tokens.error.requestId : null}
        />
      ) : tokens.data.length === 0 ? (
        <EmptyState title={t('core.apiTokens.empty')} icon="key-round" testId="user-api-tokens-empty" />
      ) : (
        <Table testId="user-api-tokens-table">
          <TableHead>
            <TableRow>
              <TableHeaderCell scope="col">{t('core.apiTokens.name')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.apiTokens.prefix')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.apiTokens.expires')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.apiTokens.lastUsed')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('core.apiTokens.created')}</TableHeaderCell>
              <TableHeaderCell scope="col">
                <span className="sr-only">{t('core.apiTokens.actions')}</span>
              </TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {tokens.data.map((token) => (
              <TableRow key={token.id} testId={`user-api-token-row-${token.id}`}>
                <TableCell>{token.name}</TableCell>
                <TableCell className="font-mono">{`${token.tokenPrefix}…`}</TableCell>
                <TableCell>
                  {formatDate(token.expiresAt)}{' '}
                  {new Date(token.expiresAt).getTime() <= Date.now() ? (
                    <Badge tone="warning">{t('core.apiTokens.expired')}</Badge>
                  ) : null}
                </TableCell>
                <TableCell>
                  {token.lastUsedAt === null ? t('core.apiTokens.never') : formatDate(token.lastUsedAt)}
                </TableCell>
                <TableCell>{formatDate(token.createdAt)}</TableCell>
                <TableCell>
                  {revoking?.id === token.id ? (
                    <Button
                      variant="danger"
                      size="sm"
                      disabled={busy}
                      onClick={() => void revoke(token)}
                      testId="revoke-user-api-token-confirm"
                    >
                      {t('core.apiTokens.confirmRevoke')}
                    </Button>
                  ) : (
                    <Button
                      variant="ghost"
                      size="sm"
                      onClick={() => setRevoking(token)}
                      testId={`revoke-user-api-token-${token.id}`}
                    >
                      {t('core.apiTokens.revoke')}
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
          <Field id="user-api-token-name" label={t('core.apiTokens.name')} error={fields.name} required>
            {(aria) => (
              <Input
                {...aria}
                testId="user-api-token-name"
                value={name}
                maxLength={200}
                onChange={(event) => setName(event.target.value)}
              />
            )}
          </Field>
          {expiryChoices.length === 0 ? null : (
            <Field id="user-api-token-expiry" label={t('core.apiTokens.expiresIn')} error={fields.expiresAt}>
              {(aria) => (
                <NativeSelect
                  {...aria}
                  testId="user-api-token-expiry"
                  value={days === undefined ? '' : String(days)}
                  onChange={(event) => setDays(Number(event.target.value))}
                >
                  {expiryChoices.map((choice) => (
                    <option key={choice} value={choice}>
                      {t('core.apiTokens.days', { count: choice })}
                    </option>
                  ))}
                </NativeSelect>
              )}
            </Field>
          )}
          <div>
            <Button type="submit" disabled={busy} aria-busy={busy || undefined} testId="create-user-api-token-submit">
              {t('core.apiTokens.createSubmit')}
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
            testId="create-user-api-token-button"
          >
            <Icon name="plus" />
            {t('core.apiTokens.create')}
          </Button>
        </div>
      )}
    </div>
  );
}

/** The tenant's `pat.max-lifetime-days` as the one choice, when it is set. */
function lifetimeChoices(value: unknown): number[] {
  return integers([value]);
}

/** `core.users.api-tokens`: the user's tokens in a dialog over the detail. */
export function UserApiTokensDialog({ record, close }: RecordActionProps): ReactNode {
  const t = useT();
  const { settings } = useBlocks();
  return (
    <Dialog
      open
      onOpenChange={(open) => {
        if (!open) {
          close();
        }
      }}
      title={t('core.apiTokens.title')}
      description={t('core.apiTokens.description')}
      testId="user-api-tokens-dialog"
      className="max-w-3xl"
      footer={
        <Button variant="secondary" onClick={close} testId="user-api-tokens-close">
          {t('core.apiTokens.done')}
        </Button>
      }
    >
      <UserTokens user={record.id} expiryChoices={lifetimeChoices(settings['pat.max-lifetime-days'])} />
    </Dialog>
  );
}

/** `kn.user-tokens`: the tokens of the user `user`, with the `expiryChoices` the view gives. */
export function UserTokensBlock({ testId, props }: ViewComponentProps): ReactNode {
  const user = typeof props.user === 'string' ? props.user : '';
  const defaultExpiry = typeof props.defaultExpiry === 'number' ? props.defaultExpiry : undefined;
  return user === '' ? null : (
    <div data-testid="user-api-tokens-block">
      <UserTokens
        key={`${testId}:${user}`}
        user={user}
        expiryChoices={integers(props.expiryChoices)}
        defaultExpiry={defaultExpiry}
      />
    </div>
  );
}
