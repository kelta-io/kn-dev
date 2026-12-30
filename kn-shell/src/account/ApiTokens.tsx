// The caller's personal access tokens (`shell.api-tokens`, route `core.account.tokens`; kn-dev spec
// p2/01 → Shell): the list, Create (when `pat.self-service-enabled`) and Revoke, through
// `/api/me/tokens`. A minted token is shown once in `api-token-created-dialog`: it lives only in
// this component's state (no web storage, no query or mutation cache entry, no log), and closing
// the dialog discards it. With `KN_MCP__USE` or `KN_MCP__ADMIN`, the dialog also shows the token as
// an MCP client's configuration (`api-token-use-with`, kn-dev spec p5/22 C16, C17): rendered from the
// same state by `useWith.ts`, so it is discarded with the token. With both, the person chooses
// kn-mcp's user or admin address (kn-dev spec p8/41 R29).
import { type ApiError, fieldErrors, isApiError, type JsonApiResource } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import {
  AlertDialog,
  Badge,
  Button,
  Dialog,
  EmptyState,
  ErrorMessage,
  Field,
  Icon,
  Input,
  type Messages,
  NativeSelect,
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
import { holds, useShell } from '../shell/context.tsx';
import { MCP_ADDRESSES, type McpAddress, renderSnippet, USE_WITH_CLIENTS } from './useWith.ts';

/** The resource type of the token API. */
export const PERSONAL_ACCESS_TOKENS = 'personal-access-tokens';
/** The expiry choices, in days (spec p2/01 → Shell). */
export const EXPIRY_CHOICES = [30, 60, 90, 180, 365] as const;
const DEFAULT_EXPIRY = 90;
const DAY_MS = 86_400_000;
/**
 * This page's messages: in its lazy chunk, not the end-user catalog (B5), added to the app's
 * catalog when the page renders. The user menu's `shell.menu.apiTokens` stays in `shellMessages`.
 */
export const API_TOKEN_MESSAGES = {
  'shell.apiTokens.title': 'API tokens',
  'shell.apiTokens.description': 'Personal access tokens let scripts and integrations call the API as you.',
  'shell.apiTokens.create': 'Create token',
  'shell.apiTokens.turnedOff': 'Your administrator has turned off API tokens.',
  'shell.apiTokens.loadFailed': 'The tokens could not be loaded',
  'shell.apiTokens.empty': 'No API tokens yet.',
  'shell.apiTokens.name': 'Name',
  'shell.apiTokens.prefix': 'Prefix',
  'shell.apiTokens.expires': 'Expires',
  'shell.apiTokens.expired': 'Expired',
  'shell.apiTokens.lastUsed': 'Last used',
  'shell.apiTokens.never': 'Never',
  'shell.apiTokens.created': 'Created',
  'shell.apiTokens.actions': 'Actions',
  'shell.apiTokens.revoke': 'Revoke',
  'shell.apiTokens.revokeTitle': 'Revoke this token?',
  'shell.apiTokens.revokeDescription': 'Anything that uses {name} stops working at once. This cannot be undone.',
  'shell.apiTokens.revokeFailed': 'The token was not revoked. Try again.',
  'shell.apiTokens.createTitle': 'Create token',
  'shell.apiTokens.nameRequired': 'Enter a name.',
  'shell.apiTokens.expiresIn': 'Expires in',
  'shell.apiTokens.days': { one: '{count} day', other: '{count} days' },
  'shell.apiTokens.createSubmit': 'Create',
  'shell.apiTokens.createFailed': 'The token was not created',
  'shell.apiTokens.createdTitle': 'Token created',
  'shell.apiTokens.copyNow': 'Copy this token now. It will not be shown again.',
  'shell.apiTokens.token': 'Token',
  'shell.apiTokens.copy': 'Copy',
  'shell.apiTokens.copied': 'Token copied',
  'shell.apiTokens.copyFailed': 'The token could not be copied',
  'shell.apiTokens.done': 'Done',
  'shell.apiTokens.useWithTitle': 'Use with an MCP client',
  'shell.apiTokens.useWithClient': 'Client',
  'shell.apiTokens.useWithAddress': 'Use it for',
  'shell.apiTokens.useWithAddress.user': 'Everyday work',
  'shell.apiTokens.useWithAddress.admin': 'Workspace setup',
  'shell.apiTokens.useWithFile': 'Add this to {file}.',
  'shell.apiTokens.useWithStores': 'The client stores this token in its configuration file.',
  'shell.apiTokens.useWithCli': 'Or, with the CLI: kelta mcp install {client}',
  'shell.apiTokens.useWithCliAdmin': 'Or, with the CLI: kelta mcp install {client} --admin',
  'shell.apiTokens.copySnippet': 'Copy',
  'shell.apiTokens.snippetCopied': 'Configuration copied',
} as const satisfies Messages;
const OWN_TOKENS = ['personal-access-tokens', 'me'] as const;

export interface ApiToken {
  readonly id: string;
  readonly name: string;
  readonly tokenPrefix: string;
  readonly expiresAt: string;
  readonly lastUsedAt: string | null;
  readonly createdAt: string;
}

const text = (value: unknown): string => (typeof value === 'string' ? value : '');

/** One `personal-access-tokens` resource; never its `token`. */
export function toApiToken(resource: JsonApiResource): ApiToken {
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

/** The choices not over `pat.max-lifetime-days`, and the default: 90, or the largest allowed. */
export function expiryChoices(maxDays: unknown): { readonly choices: readonly number[]; readonly initial: number } {
  const max = typeof maxDays === 'number' && Number.isFinite(maxDays) ? maxDays : 365;
  const allowed = EXPIRY_CHOICES.filter((days) => days <= max);
  const choices = allowed.length === 0 ? [Math.max(1, Math.floor(max))] : allowed;
  const initial = choices.includes(DEFAULT_EXPIRY) ? DEFAULT_EXPIRY : (choices[choices.length - 1] ?? DEFAULT_EXPIRY);
  return { choices, initial };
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

interface Problems {
  readonly name?: string | undefined;
  readonly expiresAt?: string | undefined;
  readonly summary: string | null;
  readonly requestId: string | null;
}

function problemsOf(error: unknown, fallback: string): Problems {
  if (!isApiError(error)) {
    return { summary: fallback, requestId: null };
  }
  const { fields, summary } = fieldErrors(error as ApiError);
  return {
    name: fields.name?.join(' '),
    expiresAt: fields.expiresAt?.join(' '),
    summary: summary.length > 0 ? summary.join(' ') : Object.keys(fields).length === 0 ? fallback : null,
    requestId: error.requestId,
  };
}

export function ApiTokens(): ReactNode {
  const { settings, now, addMessages, permissions, workspace } = useShell();
  addMessages(API_TOKEN_MESSAGES);
  const t = useT();
  const api = useApi();
  const queryClient = useQueryClient();
  const selfService = settings['pat.self-service-enabled'] !== false;
  const { choices, initial } = expiryChoices(settings['pat.max-lifetime-days']);
  const tokens = useQuery({
    queryKey: OWN_TOKENS,
    queryFn: async () => {
      const answer = await api.get<{ data?: JsonApiResource[] }>('/api/me/tokens');
      return (answer.data.data ?? []).map(toApiToken);
    },
  });
  const [creating, setCreating] = useState(false);
  const [name, setName] = useState('');
  const [days, setDays] = useState(initial);
  const [problems, setProblems] = useState<Problems>({ summary: null, requestId: null });
  const [busy, setBusy] = useState(false);
  // The minted token: here only, until the dialog closes.
  const [minted, setMinted] = useState<string | null>(null);
  const [revoking, setRevoking] = useState<ApiToken | null>(null);
  const addresses = MCP_ADDRESSES.filter(({ permission }) => holds(permissions, permission)).map(({ id }) => id);
  const [chosenAddress, setChosenAddress] = useState<McpAddress>('user');
  const address = addresses.includes(chosenAddress) ? chosenAddress : addresses[0];
  const [clientId, setClientId] = useState(USE_WITH_CLIENTS[0]?.id ?? '');
  const client = USE_WITH_CLIENTS.find((candidate) => candidate.id === clientId) ?? USE_WITH_CLIENTS[0];

  const openCreate = (): void => {
    setName('');
    setDays(initial);
    setProblems({ summary: null, requestId: null });
    setCreating(true);
  };

  async function create(event: FormEvent<HTMLFormElement>): Promise<void> {
    event.preventDefault();
    if (name.trim() === '') {
      setProblems({ name: t('shell.apiTokens.nameRequired'), summary: null, requestId: null });
      return;
    }
    setBusy(true);
    try {
      const expiresAt = new Date(now() + days * DAY_MS).toISOString();
      const answer = await api.post<{ data?: JsonApiResource }>('/api/me/tokens', {
        data: { type: PERSONAL_ACCESS_TOKENS, attributes: { name: name.trim(), expiresAt } },
      });
      const token = answer.data.data?.attributes?.token;
      setCreating(false);
      setClientId(USE_WITH_CLIENTS[0]?.id ?? '');
      setChosenAddress('user');
      setMinted(typeof token === 'string' ? token : null);
      await queryClient.invalidateQueries({ queryKey: OWN_TOKENS });
    } catch (error) {
      setProblems(problemsOf(error, t('shell.apiTokens.createFailed')));
    } finally {
      setBusy(false);
    }
  }

  async function revoke(token: ApiToken): Promise<void> {
    setBusy(true);
    try {
      await api.delete(`/api/me/tokens/${encodeURIComponent(token.id)}`);
      setRevoking(null);
      await queryClient.invalidateQueries({ queryKey: OWN_TOKENS });
    } catch {
      toast(t('shell.apiTokens.revokeFailed'), 'danger');
    } finally {
      setBusy(false);
    }
  }

  const copy = (value: string, done: string = t('shell.apiTokens.copied')): void => {
    void navigator.clipboard?.writeText(value).then(
      () => toast(done, 'success'),
      () => toast(t('shell.apiTokens.copyFailed'), 'danger'),
    );
  };

  return (
    <Page testId="api-tokens-page">
      <PageHeader
        title={t('shell.apiTokens.title')}
        description={t('shell.apiTokens.description')}
        actions={
          selfService ? (
            <Button onClick={openCreate} testId="create-api-token-button">
              <Icon name="plus" />
              {t('shell.apiTokens.create')}
            </Button>
          ) : null
        }
      />
      {selfService ? null : (
        <p data-testid="api-tokens-turned-off" className="text-muted-fg text-sm">
          {t('shell.apiTokens.turnedOff')}
        </p>
      )}
      {tokens.isPending ? (
        <div aria-busy="true">
          <Skeleton className="h-24 w-full" />
        </div>
      ) : tokens.isError ? (
        <ErrorMessage
          title={t('shell.apiTokens.loadFailed')}
          detail={isApiError(tokens.error) ? tokens.error.detail : null}
          requestId={isApiError(tokens.error) ? tokens.error.requestId : null}
        />
      ) : tokens.data.length === 0 ? (
        <EmptyState title={t('shell.apiTokens.empty')} icon="key-round" testId="api-tokens-empty" />
      ) : (
        <Table testId="api-tokens-table">
          <TableHead>
            <TableRow>
              <TableHeaderCell scope="col">{t('shell.apiTokens.name')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.apiTokens.prefix')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.apiTokens.expires')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.apiTokens.lastUsed')}</TableHeaderCell>
              <TableHeaderCell scope="col">{t('shell.apiTokens.created')}</TableHeaderCell>
              <TableHeaderCell scope="col">
                <span className="sr-only">{t('shell.apiTokens.actions')}</span>
              </TableHeaderCell>
            </TableRow>
          </TableHead>
          <TableBody>
            {tokens.data.map((token) => (
              <TableRow key={token.id} testId={`api-token-row-${token.id}`}>
                <TableCell>{token.name}</TableCell>
                <TableCell className="font-mono">{`${token.tokenPrefix}…`}</TableCell>
                <TableCell>
                  {formatDate(token.expiresAt)}{' '}
                  {new Date(token.expiresAt).getTime() <= now() ? (
                    <Badge tone="warning">{t('shell.apiTokens.expired')}</Badge>
                  ) : null}
                </TableCell>
                <TableCell>
                  {token.lastUsedAt === null ? t('shell.apiTokens.never') : formatDate(token.lastUsedAt)}
                </TableCell>
                <TableCell>{formatDate(token.createdAt)}</TableCell>
                <TableCell>
                  <Button
                    variant="ghost"
                    size="sm"
                    onClick={() => setRevoking(token)}
                    testId={`revoke-api-token-${token.id}`}
                  >
                    {t('shell.apiTokens.revoke')}
                  </Button>
                </TableCell>
              </TableRow>
            ))}
          </TableBody>
        </Table>
      )}
      <Dialog
        open={creating}
        onOpenChange={setCreating}
        title={t('shell.apiTokens.createTitle')}
        testId="create-api-token-dialog"
      >
        <form noValidate onSubmit={(event) => void create(event)} className="flex flex-col gap-4">
          {problems.summary === null ? null : (
            <ErrorMessage
              title={t('shell.apiTokens.createFailed')}
              detail={problems.summary}
              requestId={problems.requestId}
            />
          )}
          <Field id="api-token-name" label={t('shell.apiTokens.name')} error={problems.name} required>
            {(aria) => (
              <Input
                {...aria}
                testId="api-token-name"
                value={name}
                maxLength={200}
                onChange={(event) => setName(event.target.value)}
              />
            )}
          </Field>
          <Field id="api-token-expiry" label={t('shell.apiTokens.expiresIn')} error={problems.expiresAt}>
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="api-token-expiry"
                value={String(days)}
                onChange={(event) => setDays(Number(event.target.value))}
              >
                {choices.map((choice) => (
                  <option key={choice} value={choice}>
                    {t('shell.apiTokens.days', { count: choice })}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          <div>
            <Button type="submit" disabled={busy} aria-busy={busy || undefined} testId="create-api-token-submit">
              {t('shell.apiTokens.createSubmit')}
            </Button>
          </div>
        </form>
      </Dialog>
      <Dialog
        open={minted !== null}
        onOpenChange={(open) => {
          if (!open) {
            setMinted(null);
          }
        }}
        title={t('shell.apiTokens.createdTitle')}
        description={t('shell.apiTokens.copyNow')}
        testId="api-token-created-dialog"
        footer={
          <Button variant="secondary" onClick={() => setMinted(null)} testId="api-token-created-done">
            {t('shell.apiTokens.done')}
          </Button>
        }
      >
        {minted === null ? null : (
          <div className="flex flex-col gap-2">
            <Input
              readOnly
              aria-label={t('shell.apiTokens.token')}
              testId="api-token-value"
              value={minted}
              className="font-mono"
              onFocus={(event) => event.target.select()}
            />
            <div>
              <Button variant="secondary" size="sm" onClick={() => copy(minted)} testId="copy-api-token-button">
                <Icon name="copy" />
                {t('shell.apiTokens.copy')}
              </Button>
            </div>
            {address !== undefined && client !== undefined ? (
              <UseWith
                addresses={addresses}
                address={address}
                onAddress={setChosenAddress}
                clientId={client.id}
                onClient={setClientId}
                snippet={renderSnippet(client, {
                  origin: window.location.origin,
                  slug: workspace.slug,
                  address,
                  token: minted,
                })}
                file={client.http.file}
                onCopy={(snippet) => copy(snippet, t('shell.apiTokens.snippetCopied'))}
              />
            ) : null}
          </div>
        )}
      </Dialog>
      <AlertDialog
        open={revoking !== null}
        onOpenChange={(open) => {
          if (!open) {
            setRevoking(null);
          }
        }}
        title={t('shell.apiTokens.revokeTitle')}
        description={t('shell.apiTokens.revokeDescription', { name: revoking?.name ?? '' })}
        confirmLabel={t('shell.apiTokens.revoke')}
        tone="danger"
        busy={busy}
        confirmTestId="revoke-api-token-confirm"
        onConfirm={() => {
          if (revoking !== null) {
            void revoke(revoking);
          }
        }}
      />
    </Page>
  );
}

/** The token as an MCP client's configuration (kn-dev spec p5/22 C16); never stored. */
function UseWith(props: {
  /** The addresses the person may use; the choice shows only when there are two. */
  readonly addresses: readonly McpAddress[];
  readonly address: McpAddress;
  readonly onAddress: (address: McpAddress) => void;
  readonly clientId: string;
  readonly onClient: (id: string) => void;
  readonly snippet: string;
  readonly file: string;
  readonly onCopy: (snippet: string) => void;
}): ReactNode {
  const t = useT();
  return (
    <section data-testid="api-token-use-with" className="mt-2 flex flex-col gap-2 border-t pt-3">
      <h3 className="font-medium text-sm">{t('shell.apiTokens.useWithTitle')}</h3>
      {props.addresses.length > 1 ? (
        <Field id="api-token-use-with-address" label={t('shell.apiTokens.useWithAddress')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="api-token-use-with-address"
              value={props.address}
              onChange={(event) => props.onAddress(event.target.value === 'admin' ? 'admin' : 'user')}
            >
              {props.addresses.map((choice) => (
                <option key={choice} value={choice}>
                  {t(`shell.apiTokens.useWithAddress.${choice}`)}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      ) : null}
      <Field id="api-token-use-with-client" label={t('shell.apiTokens.useWithClient')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId="api-token-use-with-client"
            value={props.clientId}
            onChange={(event) => props.onClient(event.target.value)}
          >
            {USE_WITH_CLIENTS.map((choice) => (
              <option key={choice.id} value={choice.id}>
                {choice.title}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      <p className="text-muted-fg text-sm">{t('shell.apiTokens.useWithFile', { file: props.file })}</p>
      <pre data-testid="api-token-snippet" className="max-h-64 overflow-auto rounded-md bg-muted p-3 font-mono text-xs">
        {props.snippet}
      </pre>
      <div>
        <Button
          variant="secondary"
          size="sm"
          onClick={() => props.onCopy(props.snippet)}
          testId="copy-api-token-snippet"
        >
          <Icon name="copy" />
          {t('shell.apiTokens.copySnippet')}
        </Button>
      </div>
      <p className="text-muted-fg text-sm">{t('shell.apiTokens.useWithStores')}</p>
      <p className="text-muted-fg text-sm">
        {t(props.address === 'admin' ? 'shell.apiTokens.useWithCliAdmin' : 'shell.apiTokens.useWithCli', {
          client: props.clientId,
        })}
      </p>
    </section>
  );
}
