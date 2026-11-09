// `kn.config-git` (kn-dev spec p3/15 C15): the git setup page's block.
//
// - The connection (C1): the six local settings `config.git.*`, read from `/api/admin/settings`
//   with this tenant's own values and saved as tenant setting values, the credential first. The
//   credential is a picker of the tenant's credentials of the types its definition's `x-kn-ref`
//   names (`github-token`), by name; the chosen one's `repository` and `apiBaseUrl` are shown. A
//   `400` at `/data/attributes/value` shows at its control; a `403` is the form's error.
// - Save to git (C4): an explicit confirm that shows the destination (the repository, the base
//   branch, the save branch) and an optional title, then one `POST /api/config-git-pushes`.
// - The saves (C3): `GET /api/config-git-pushes?sort=-queuedAt`, paged, with each row's status,
//   outcome or code, pull request link (C13: `pullRequestUrl` only), counts, requester and finish;
//   read again every `PUSH_POLL_MS` while a row is `QUEUED` or `RUNNING`.
// - Drift (C9): for a reader with `MANAGE_WORKFLOWS` only, the latest `job-runs` row of the
//   scheduled job `config-git-drift`, with a link to the job through the `scheduledJobRoute` prop.
//   Without the permission the section is absent and nothing is requested.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { fetchAllByKey, filterParam } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import {
  Badge,
  Button,
  Checkbox,
  Dialog,
  EmptyState,
  ErrorMessage,
  Field,
  Input,
  Label,
  NativeSelect,
  Page,
  PageHeader,
  Section,
  Skeleton,
  Table,
  TableCell,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { type QueryKey, useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useRef, useState } from 'react';
import { CONFIG_GIT_DRIFT_JOB, CONFIG_GIT_PUSHES, CREDENTIALS, JOB_RUNS, SCHEDULED_JOBS } from '../../api.ts';
import { routeOf } from '../pages/props.ts';
import {
  CONNECTION,
  CONNECTION_KEYS,
  type Connection,
  type ConnectionDraft,
  type ConnectionName,
  changesOf,
  connectionOf,
  credentialTypesOf,
  type DriftRun,
  draftOf,
  driftOf,
  isPushCode,
  mayWrite,
  type Push,
  type PushStatus,
  pullRequestHref,
  pushCodeSegment,
  pushPollDelay,
  RUN_STATUS_KEYS,
  requesterOf,
  type SaveFailure,
  saveBody,
  saveBranchOf,
  saveFailure,
  settingFailure,
  titleValid,
} from './configGit.ts';
import { readSettings, type SettingsRead, saveOverride } from './settings.ts';

const PAGE_SIZE = 20;

interface CredentialRow {
  readonly id: string;
  readonly attributes: {
    readonly name: string;
    readonly displayName?: string | null;
    readonly active?: boolean;
    readonly properties?: Readonly<Record<string, unknown>>;
  };
}

interface PushPage {
  readonly data: readonly Push[];
  readonly included?: readonly unknown[];
  readonly links?: { readonly next?: string | null };
}

const baseKey = (slug: string): QueryKey => [...recordKeys.all(slug), 'config-git'];
const settingsKey = (slug: string): QueryKey => [...baseKey(slug), 'settings'];
export const pushesKey = (slug: string, page?: number): QueryKey =>
  page === undefined
    ? [...recordKeys.collection(slug, CONFIG_GIT_PUSHES), 'config-git']
    : [...recordKeys.collection(slug, CONFIG_GIT_PUSHES), 'config-git', page];

const when = (value: string | null | undefined): string =>
  value === null || value === undefined || Number.isNaN(Date.parse(value))
    ? ''
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(value));

const property = (row: CredentialRow | undefined, name: string): string | null => {
  const value = row?.attributes.properties?.[name];
  return typeof value === 'string' && value !== '' ? value : null;
};

/** Where saves go: the chosen credential's binding properties (C1), when readable. */
interface Destination {
  readonly credential: string | null;
  readonly row: CredentialRow | undefined;
  /** False when the caller may not read credentials. */
  readonly readable: boolean;
}

function DestinationLines({
  destination,
  testId,
}: {
  readonly destination: Destination;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  if (destination.credential === null) {
    return null;
  }
  const repository = property(destination.row, 'repository');
  const apiBaseUrl = property(destination.row, 'apiBaseUrl');
  if (repository === null) {
    return (
      <p className="text-muted-fg text-sm" data-testid={testId}>
        {t(destination.readable ? 'core.configGit.noDestination' : 'core.configGit.unknownDestination')}
      </p>
    );
  }
  return (
    <dl className="grid grid-cols-[max-content_1fr] gap-x-3 gap-y-1 text-sm" data-testid={testId}>
      <dt>{t('core.configGit.repository')}</dt>
      <dd className="break-all font-mono" data-testid={`${testId}-repository`}>
        {repository}
      </dd>
      {apiBaseUrl === null ? null : (
        <>
          <dt>{t('core.configGit.apiBaseUrl')}</dt>
          <dd className="break-all font-mono" data-testid={`${testId}-api-base-url`}>
            {apiBaseUrl}
          </dd>
        </>
      )}
    </dl>
  );
}

function ConnectionForm({
  read,
  credentials,
  credentialsReadable,
  onSaved,
}: {
  readonly read: SettingsRead;
  readonly credentials: readonly CredentialRow[];
  readonly credentialsReadable: boolean;
  readonly onSaved: () => Promise<void>;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const permissions = usePermissions();
  const stored = connectionOf(read);
  const [draft, setDraft] = useState<ConnectionDraft>(() => draftOf(stored));
  const [fieldErrors, setFieldErrors] = useState<Partial<Record<ConnectionName, string>>>({});
  const [failure, setFailure] = useState<string | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const changes = changesOf(stored, draft);
  const set = (name: ConnectionName, value: string | boolean) => {
    setDraft((current) => ({ ...current, [name]: value }));
    setNotice(null);
  };
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setFailure(null);
    setFieldErrors({});
    setNotice(null);
    setBusy(true);
    let failed = false;
    for (const change of changes) {
      try {
        await saveOverride(api, change.setting.key, read.overrides.get(change.setting.key), change.value);
      } catch (error) {
        const refusal = settingFailure(error, change.setting);
        if (refusal.field === null) {
          setFailure(refusal.key);
        } else {
          setFieldErrors({ [refusal.field]: refusal.key });
        }
        failed = true;
        break;
      }
    }
    // Written values are read back either way; a refused one keeps its draft.
    await onSaved();
    setBusy(false);
    if (!failed) {
      setNotice('core.configGit.connectionSaved');
    }
  };
  const listed = credentials.some((row) => row.attributes.name === draft.credential);
  const chosen: Destination = {
    credential: draft.credential === '' ? null : draft.credential,
    row: credentials.find((row) => row.attributes.name === draft.credential),
    readable: credentialsReadable,
  };
  const held = permissions.systemPermissions;
  return (
    <Section title={t('core.configGit.connection')} testId="config-git-connection">
      <p className="text-muted-fg text-sm">{t('core.configGit.connectionHint')}</p>
      <form
        className="grid gap-3"
        onSubmit={(event) => void submit(event)}
        data-testid="config-git-connection-form"
        autoComplete="off"
      >
        {CONNECTION.map((setting) => {
          const id = `config-git-${setting.name}`;
          const disabled = busy || !mayWrite(read, setting.key, held);
          const error = fieldErrors[setting.name];
          if (setting.control === 'boolean') {
            return (
              <div className="grid gap-1" key={setting.key}>
                <div className="flex items-center gap-2">
                  <Checkbox
                    id={id}
                    testId={setting.testId}
                    checked={draft.allowPublicRepository}
                    disabled={disabled}
                    aria-describedby={`${id}-hint`}
                    onCheckedChange={(checked) => set('allowPublicRepository', checked === true)}
                  />
                  <Label htmlFor={id}>{t(setting.labelKey)}</Label>
                </div>
                <p id={`${id}-hint`} className="text-muted-fg text-xs">
                  {t(setting.hintKey)}
                </p>
                {error === undefined ? null : (
                  <p role="alert" className="text-danger text-xs">
                    {t(error)}
                  </p>
                )}
              </div>
            );
          }
          return (
            <Field
              key={setting.key}
              id={id}
              label={t(setting.labelKey)}
              description={t(setting.hintKey)}
              error={error === undefined ? null : t(error)}
            >
              {(aria) =>
                setting.control === 'credential' ? (
                  <NativeSelect
                    {...aria}
                    testId={setting.testId}
                    value={draft.credential}
                    disabled={disabled}
                    onChange={(event) => set('credential', event.target.value)}
                  >
                    <option value="">{t('core.configGit.notConnected')}</option>
                    {listed || draft.credential === '' ? null : (
                      <option value={draft.credential}>{draft.credential}</option>
                    )}
                    {credentials.map((row) => (
                      <option key={row.id} value={row.attributes.name}>
                        {t(
                          row.attributes.active === false
                            ? 'core.configGit.credentialInactive'
                            : 'core.configGit.credentialOption',
                          {
                            label:
                              row.attributes.displayName === undefined ||
                              row.attributes.displayName === null ||
                              row.attributes.displayName === ''
                                ? row.attributes.name
                                : row.attributes.displayName,
                            name: row.attributes.name,
                          },
                        )}
                      </option>
                    ))}
                  </NativeSelect>
                ) : (
                  <Input
                    {...aria}
                    testId={setting.testId}
                    value={draft[setting.name as Exclude<ConnectionName, 'allowPublicRepository'>]}
                    disabled={disabled}
                    onChange={(event) => set(setting.name, event.target.value)}
                  />
                )
              }
            </Field>
          );
        })}
        <DestinationLines destination={chosen} testId="config-git-credential-destination" />
        {failure === null ? null : <ErrorMessage title={t(failure)} testId="config-git-connection-error" />}
        {notice === null ? null : (
          <p role="status" className="text-sm" data-testid="config-git-connection-notice">
            {t(notice)}
          </p>
        )}
        <div className="flex gap-2">
          <Button type="submit" disabled={busy || changes.length === 0} testId="config-git-connection-save">
            {t('core.configGit.saveConnection')}
          </Button>
        </div>
      </form>
    </Section>
  );
}

/** The destination as a save will use it: the stored connection, never the unsaved draft. */
function DestinationSummary({
  connection,
  destination,
  testId,
}: {
  readonly connection: Connection;
  readonly destination: Destination;
  readonly testId: string;
}): ReactNode {
  const t = useT();
  const repository = property(destination.row, 'repository');
  return (
    <dl className="grid grid-cols-[max-content_1fr] gap-x-3 gap-y-1 text-sm" data-testid={testId}>
      <dt>{t('core.configGit.repository')}</dt>
      <dd className="break-all font-mono" data-testid={`${testId}-repository`}>
        {repository ??
          t(
            connection.credential === null
              ? 'core.configGit.notConnected'
              : destination.readable
                ? 'core.configGit.noDestination'
                : 'core.configGit.unknownDestination',
          )}
      </dd>
      <dt>{t('core.configGit.baseBranch')}</dt>
      <dd className="break-all font-mono" data-testid={`${testId}-base-branch`}>
        {connection.branch === '' ? t('core.configGit.defaultBranch') : connection.branch}
      </dd>
      <dt>{t('core.configGit.saveBranch')}</dt>
      <dd className="break-all font-mono" data-testid={`${testId}-save-branch`}>
        {saveBranchOf(connection)}
      </dd>
    </dl>
  );
}

function SaveToGit({
  connection,
  destination,
  onQueued,
  onRefused,
}: {
  readonly connection: Connection;
  readonly destination: Destination;
  readonly onQueued: (push: Push) => void;
  readonly onRefused: () => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const [open, setOpen] = useState(false);
  const [title, setTitle] = useState('');
  const [busy, setBusy] = useState(false);
  const [failure, setFailure] = useState<SaveFailure | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const running = useRef(false);
  const titleBad = !titleValid(title);
  const close = () => {
    setOpen(false);
    setFailure(null);
  };
  const confirm = async () => {
    // Disabled synchronously: a double click posts once.
    if (running.current || titleBad) return;
    running.current = true;
    setBusy(true);
    setFailure(null);
    try {
      const answer = await api.post<{ readonly data?: Push }>(`/api/${CONFIG_GIT_PUSHES}`, saveBody(title.trim()));
      const push = answer.data.data;
      setOpen(false);
      setTitle('');
      setNotice('core.configGit.saveQueued');
      if (push !== undefined) onQueued(push);
    } catch (error) {
      const refusal = saveFailure(error);
      setFailure(refusal);
      if (refusal.pushId !== null) onRefused();
    } finally {
      running.current = false;
      setBusy(false);
    }
  };
  const connected = connection.credential !== null;
  return (
    <Section title={t('core.configGit.saveSection')} testId="config-git-save-section">
      <p className="text-muted-fg text-sm">{t('core.configGit.saveEffect')}</p>
      <DestinationSummary connection={connection} destination={destination} testId="config-git-destination" />
      {connected ? null : (
        <p className="text-muted-fg text-sm" data-testid="config-git-not-connected">
          {t('core.configGit.notConfigured')}
        </p>
      )}
      {notice === null ? null : (
        <p role="status" className="text-sm" data-testid="config-git-save-notice">
          {t(notice)}
        </p>
      )}
      <div>
        <Button
          disabled={!connected}
          onClick={() => {
            setNotice(null);
            setFailure(null);
            setOpen(true);
          }}
          testId="config-git-save"
        >
          {t('core.configGit.save')}
        </Button>
      </div>
      <Dialog
        open={open}
        onOpenChange={(next) => {
          if (!next) close();
        }}
        title={t('core.configGit.saveTitle')}
        description={t('core.configGit.saveEffect')}
        testId="config-git-save-dialog"
        footer={
          <>
            <Button variant="secondary" onClick={close} testId="config-git-save-cancel">
              {t('core.configGit.cancel')}
            </Button>
            <Button disabled={busy || titleBad} onClick={() => void confirm()} testId="config-git-save-confirm">
              {t(busy ? 'core.configGit.saving' : 'core.configGit.confirm')}
            </Button>
          </>
        }
      >
        <div className="grid gap-3">
          <DestinationSummary connection={connection} destination={destination} testId="config-git-save-target" />
          <Field
            id="config-git-title"
            label={t('core.configGit.titleLabel')}
            description={t('core.configGit.titleHint')}
            error={titleBad ? t('core.configGit.titleInvalid') : null}
          >
            {(aria) => (
              <Input
                {...aria}
                testId="config-git-title"
                value={title}
                disabled={busy}
                onChange={(event) => setTitle(event.target.value)}
              />
            )}
          </Field>
          {failure === null ? null : (
            <ErrorMessage title={t(failure.key)} requestId={failure.requestId} testId="config-git-save-error" />
          )}
        </div>
      </Dialog>
    </Section>
  );
}

const STATUS_TONE: Readonly<Record<PushStatus, 'neutral' | 'primary' | 'success' | 'danger'>> = {
  QUEUED: 'neutral',
  RUNNING: 'primary',
  SUCCEEDED: 'success',
  FAILED: 'danger',
};
const STATUS_KEY: Readonly<Record<PushStatus, string>> = {
  QUEUED: 'core.configGit.statusQueued',
  RUNNING: 'core.configGit.statusRunning',
  SUCCEEDED: 'core.configGit.statusSucceeded',
  FAILED: 'core.configGit.statusFailed',
};

/** A push's result: the outcome of a success, the code of a failure, nothing while live. */
function PushResult({ push }: { readonly push: Push }): ReactNode {
  const t = useT();
  const { status, outcome, errorCode } = push.attributes;
  if (status === 'SUCCEEDED') {
    return (
      <span data-testid="config-git-push-result">
        {t(outcome === 'NO_CHANGES' ? 'core.configGit.noChanges' : 'core.configGit.committed')}
      </span>
    );
  }
  if (status !== 'FAILED') {
    return null;
  }
  return (
    <span className="grid gap-0.5" data-testid="config-git-push-result">
      {isPushCode(errorCode) ? (
        <>
          <code className="text-xs">{errorCode}</code>
          <span>{t(`core.configGit.code.${pushCodeSegment(errorCode)}`)}</span>
        </>
      ) : (
        <span>{t('core.configGit.failedUnknown')}</span>
      )}
    </span>
  );
}

function PullRequestLink({ push }: { readonly push: Push }): ReactNode {
  const t = useT();
  const href = pullRequestHref(push);
  const number = push.attributes.pullRequestNumber;
  if (href === null || typeof number !== 'number') {
    return null;
  }
  const closed = push.attributes.status === 'SUCCEEDED' && push.attributes.outcome === 'NO_CHANGES';
  return (
    // R18: the link is `pullRequestHref(…)` itself, the one bound URL check-bundles admits.
    <a
      className="text-primary underline-offset-4 hover:underline"
      href={pullRequestHref(push) ?? undefined}
      target="_blank"
      rel="noopener noreferrer"
      data-testid="config-git-pull-request"
    >
      {t(closed ? 'core.configGit.pullRequestClosed' : 'core.configGit.pullRequestLink', { number })}
    </a>
  );
}

const counted = (value: number | null | undefined): value is number => typeof value === 'number';

function PushList({ page, setPage }: { readonly page: number; readonly setPage: (page: number) => void }): ReactNode {
  const t = useT();
  const api = useApi();
  const pushes = useQuery({
    queryKey: pushesKey(api.slug, page),
    queryFn: async ({ signal }) =>
      (
        await api.get<PushPage>(`/api/${CONFIG_GIT_PUSHES}`, {
          signal,
          query: {
            sort: '-queuedAt',
            'page[number]': String(page),
            'page[size]': String(PAGE_SIZE),
            include: 'requestedBy',
          },
        })
      ).data,
    refetchInterval: (query) => pushPollDelay(query.state.data?.data),
  });
  const rows = pushes.data?.data ?? [];
  return (
    <Section title={t('core.configGit.pushes')} testId="config-git-pushes">
      {pushes.isPending ? <Skeleton /> : null}
      {pushes.isError ? (
        <ErrorMessage
          title={t('core.configGit.pushesError')}
          onRetry={() => void pushes.refetch()}
          testId="config-git-pushes-error"
        />
      ) : null}
      {pushes.data !== undefined && rows.length === 0 ? (
        <EmptyState title={t('core.configGit.noPushes')} testId="config-git-pushes-empty" />
      ) : null}
      {rows.length === 0 ? null : (
        <Table aria-label={t('core.configGit.pushes')} testId="config-git-push-table">
          <thead>
            <TableRow>
              <TableHeaderCell>{t('core.configGit.status')}</TableHeaderCell>
              <TableHeaderCell>{t('core.configGit.result')}</TableHeaderCell>
              <TableHeaderCell>{t('core.configGit.pullRequest')}</TableHeaderCell>
              <TableHeaderCell>{t('core.configGit.changes')}</TableHeaderCell>
              <TableHeaderCell>{t('core.configGit.requestedBy')}</TableHeaderCell>
              <TableHeaderCell>{t('core.configGit.finishedAt')}</TableHeaderCell>
            </TableRow>
          </thead>
          <tbody>
            {rows.map((push, index) => {
              const { written, removed, unchanged } = push.attributes;
              return (
                <TableRow
                  key={push.id}
                  testId={`config-git-push-${index}`}
                  data-id={push.id}
                  data-status={push.attributes.status}
                >
                  <TableCell>
                    <Badge tone={STATUS_TONE[push.attributes.status] ?? 'neutral'}>
                      {t(STATUS_KEY[push.attributes.status] ?? 'core.configGit.statusQueued')}
                    </Badge>
                    {push.attributes.title === null || push.attributes.title === undefined ? null : (
                      <div className="text-muted-fg text-xs">{push.attributes.title}</div>
                    )}
                  </TableCell>
                  <TableCell>
                    <PushResult push={push} />
                  </TableCell>
                  <TableCell>
                    <PullRequestLink push={push} />
                  </TableCell>
                  <TableCell>
                    {counted(written) && counted(removed) && counted(unchanged)
                      ? t('core.configGit.counts', { written, removed, unchanged })
                      : null}
                  </TableCell>
                  <TableCell>{requesterOf(push, pushes.data?.included ?? [])}</TableCell>
                  <TableCell>{when(push.attributes.finishedAt)}</TableCell>
                </TableRow>
              );
            })}
          </tbody>
        </Table>
      )}
      <div className="flex gap-2">
        <Button variant="secondary" size="sm" disabled={page === 1} onClick={() => setPage(page - 1)}>
          {t('core.configGit.previous')}
        </Button>
        <Button
          variant="secondary"
          size="sm"
          disabled={(pushes.data?.links?.next ?? null) === null}
          onClick={() => setPage(page + 1)}
        >
          {t('core.configGit.next')}
        </Button>
      </div>
    </Section>
  );
}

interface JobRow {
  readonly id: string;
}

/** The drift job's latest run (C9), for a `MANAGE_WORKFLOWS` reader. */
function Drift({ route }: { readonly route: string | undefined }): ReactNode {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const job = useQuery({
    queryKey: [...baseKey(api.slug), 'drift-job'],
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: readonly JobRow[] }>(`/api/${SCHEDULED_JOBS}`, {
          signal,
          query: { 'filter[name][eq]': CONFIG_GIT_DRIFT_JOB, 'page[size]': '1' },
        })
      ).data.data[0] ?? null,
  });
  const jobId = job.data?.id ?? null;
  const run = useQuery({
    queryKey: [...baseKey(api.slug), 'drift-run', jobId],
    enabled: jobId !== null,
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: readonly DriftRun[] }>(`/api/${JOB_RUNS}`, {
          signal,
          query: { 'filter[scheduledJob][eq]': jobId ?? '', sort: '-queuedAt', 'page[size]': '1' },
        })
      ).data.data[0] ?? null,
  });
  const latest = run.data ?? null;
  const output = latest === null ? null : driftOf(latest.attributes.output);
  const failedWith = latest?.attributes.status === 'FAILED' ? latest.attributes.errorDetail : null;
  const link = route !== undefined && jobId !== null && navigation.has(route);
  let body: ReactNode;
  if (job.isPending || (jobId !== null && run.isPending)) {
    body = <Skeleton />;
  } else if (job.isError || run.isError) {
    body = (
      <ErrorMessage
        title={t('core.configGit.driftError')}
        onRetry={() => {
          void job.refetch();
          if (jobId !== null) void run.refetch();
        }}
        testId="config-git-drift-error"
      />
    );
  } else if (jobId === null) {
    body = <p className="text-muted-fg text-sm">{t('core.configGit.driftNoJob')}</p>;
  } else if (latest === null) {
    body = <p className="text-muted-fg text-sm">{t('core.configGit.driftNoRun')}</p>;
  } else {
    body = (
      <div className="grid gap-2 text-sm" data-testid="config-git-drift-run" data-status={latest.attributes.status}>
        <p className="flex flex-wrap items-center gap-2">
          <Badge tone={latest.attributes.status === 'FAILED' ? 'danger' : 'neutral'}>
            {t(RUN_STATUS_KEYS[latest.attributes.status] ?? 'core.configGit.runQueued')}
          </Badge>
          <span>{when(latest.attributes.finishedAt)}</span>
        </p>
        {output === null ? null : output.configured ? (
          <dl className="grid grid-cols-[max-content_1fr] gap-x-3 gap-y-1" data-testid="config-git-drift-output">
            <dt>{t('core.configGit.driftState')}</dt>
            <dd>
              <Badge tone={output.inSync ? 'success' : 'warning'} testId="config-git-drift-in-sync">
                {t(output.inSync ? 'core.configGit.inSync' : 'core.configGit.drifted')}
              </Badge>
            </dd>
            <dt>{t('core.configGit.changes')}</dt>
            <dd data-testid="config-git-drift-counts">
              {t('core.configGit.driftCounts', {
                written: output.written,
                removed: output.removed,
                unchanged: output.unchanged,
              })}
            </dd>
            <dt>{t('core.configGit.repository')}</dt>
            <dd className="break-all font-mono">{output.repository}</dd>
            <dt>{t('core.configGit.baseBranch')}</dt>
            <dd className="break-all font-mono">{output.baseBranch}</dd>
            <dt>{t('core.configGit.commit')}</dt>
            <dd className="font-mono">{output.commit.slice(0, 12)}</dd>
            <dt>{t('core.configGit.environment')}</dt>
            <dd className="font-mono">{output.environment}</dd>
          </dl>
        ) : (
          <p data-testid="config-git-drift-output">{t('core.configGit.driftNotConfigured')}</p>
        )}
        {failedWith === null || failedWith === undefined ? null : isPushCode(failedWith) ? (
          <p data-testid="config-git-drift-failure">
            <code className="text-xs">{failedWith}</code> {t(`core.configGit.code.${pushCodeSegment(failedWith)}`)}
          </p>
        ) : (
          <p data-testid="config-git-drift-failure">{t('core.configGit.failedUnknown')}</p>
        )}
      </div>
    );
  }
  return (
    <Section title={t('core.configGit.drift')} testId="config-git-drift">
      <p className="text-muted-fg text-sm">{t('core.configGit.driftHint')}</p>
      {body}
      {link ? (
        <a
          className="text-primary text-sm underline-offset-4 hover:underline"
          href={navigation.href(route, { collection: SCHEDULED_JOBS, id: jobId })}
          data-testid="config-git-drift-job"
        >
          {t('core.configGit.openJob')}
        </a>
      ) : null}
    </Section>
  );
}

export function ConfigGit({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const permissions = usePermissions();
  const [page, setPage] = useState(1);
  const settings = useQuery({
    queryKey: settingsKey(api.slug),
    queryFn: ({ signal }) => readSettings(api, signal, CONNECTION_KEYS),
  });
  const types = settings.data === undefined ? [] : credentialTypesOf(settings.data);
  const credentials = useQuery({
    queryKey: [...baseKey(api.slug), CREDENTIALS, types],
    enabled: settings.data !== undefined,
    retry: false,
    queryFn: ({ signal }) =>
      fetchAllByKey<CredentialRow>(
        api,
        `/api/${CREDENTIALS}`,
        'name',
        types.length === 0 ? [] : [filterParam('credentialType', 'in', types)],
        { signal },
      ),
  });
  const rows = credentials.data ?? [];
  const connection = settings.data === undefined ? null : connectionOf(settings.data);
  const destination: Destination = {
    credential: connection?.credential ?? null,
    row: rows.find((row) => row.attributes.name === connection?.credential),
    readable: !credentials.isError,
  };
  const onQueued = (push: Push) => {
    setPage(1);
    queries.setQueryData<PushPage>(pushesKey(api.slug, 1), (old) =>
      old === undefined ? old : { ...old, data: [push, ...old.data.filter((row) => row.id !== push.id)] },
    );
    void queries.invalidateQueries({ queryKey: pushesKey(api.slug) });
  };
  return (
    <Page testId="config-git">
      <PageHeader title={t('core.configGit.title')} description={t('core.configGit.description')} />
      {settings.isPending || (settings.data !== undefined && credentials.isPending) ? <Skeleton /> : null}
      {settings.isError ? (
        <ErrorMessage
          title={t('core.configGit.loadError')}
          onRetry={() => void settings.refetch()}
          testId="config-git-error"
        />
      ) : null}
      {settings.data === undefined || connection === null || credentials.isPending ? null : (
        <>
          <ConnectionForm
            read={settings.data}
            credentials={rows}
            credentialsReadable={!credentials.isError}
            onSaved={() => queries.invalidateQueries({ queryKey: settingsKey(api.slug) })}
          />
          <SaveToGit
            connection={connection}
            destination={destination}
            onQueued={onQueued}
            onRefused={() => void queries.invalidateQueries({ queryKey: pushesKey(api.slug) })}
          />
        </>
      )}
      <PushList page={page} setPage={setPage} />
      {permissions.systemPermissions.MANAGE_WORKFLOWS === true ? (
        <Drift route={routeOf(props.scheduledJobRoute)} />
      ) : null}
    </Page>
  );
}
