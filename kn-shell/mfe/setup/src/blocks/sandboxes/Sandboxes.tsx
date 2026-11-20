// `kn.sandboxes` (kn-dev spec p6/03 → The setup page): the setup block of the seeded view
// `core.sandboxes`.
//
// - The list: `GET /api/admin/sandboxes`, newest first as the server answers (no `sort`), paged,
//   with each row's name, slug, status, `failure.code` with its message, and last copy; read again
//   every `POLL_MS` while a row is `PROVISIONING` or `ARCHIVING`.
// - New sandbox: a form of `name`, `description` and `copyConfig` (default on), one `POST`; a
//   refusal shows at its pointer (`409 unique` with `meta.conflicting` names the row it hits).
// - Refresh, for the owner only (the row's `requestedBy` is the signed-in user, read from
//   `/api/me`): `POST …/refresh-plans`, the plan shown with the packages page's rendering (spec
//   p2/36), its access changes, `touchesAdministrators`, the rebound values and the exclusions;
//   Apply posts `…/refreshes` with the plan's digest, never before the plan is shown and never
//   past an unticked destructive step. `409 PLAN_STALE` plans again and says so.
// - Archive: a confirm naming the slug as the server returned it, then `POST …/archives`.
//
// Every write control is hidden without `MANAGE_SANDBOXES`; the server decides either way.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { isApiError, type JsonApiResource } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { usePermissions } from '@kn/shell-api';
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
  Page,
  PageHeader,
  Section,
  Skeleton,
  Table,
  TableCell,
  TableHeaderCell,
  TableRow,
  Textarea,
  useT,
} from '@kn/ui';
import { type QueryKey, useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { SANDBOX_ARCHIVES, SANDBOX_REFRESH_PLANS, SANDBOXES, SANDBOXES_PATH, sandboxActionPath } from '../../api.ts';
import { PrivilegedConfirm } from '../pages/confirm.tsx';
import { type ApplyBlock, applyBlock } from '../pages/packages/model.ts';
import { PlanView } from '../pages/packages/PlanView.tsx';
import {
  type CreateDraft,
  type CreateFailure,
  codeSegment,
  createBody,
  createFailure,
  EMPTY_DRAFT,
  isSandboxCode,
  isStale,
  mayArchive,
  mayRefresh,
  pollDelay,
  type RefreshPlan,
  readRefreshPlan,
  readSandbox,
  refreshBody,
  refusalCode,
  type Sandbox,
  type SandboxStatus,
} from './sandboxes.ts';

const PAGE_SIZE = 20;

interface SandboxPage {
  readonly rows: readonly Sandbox[];
  readonly hasNext: boolean;
}

export const sandboxesKey = (slug: string, page?: number): QueryKey =>
  page === undefined
    ? [...recordKeys.collection(slug, SANDBOXES), 'kn.sandboxes']
    : [...recordKeys.collection(slug, SANDBOXES), 'kn.sandboxes', page];

const when = (value: string | null): string =>
  value === null || Number.isNaN(Date.parse(value))
    ? ''
    : new Intl.DateTimeFormat(undefined, { dateStyle: 'medium', timeStyle: 'short' }).format(new Date(value));

const STATUS_TONE: Readonly<Record<SandboxStatus, 'neutral' | 'primary' | 'success' | 'warning' | 'danger'>> = {
  PROVISIONING: 'primary',
  ACTIVE: 'success',
  FAILED: 'danger',
  ARCHIVING: 'warning',
  ARCHIVED: 'neutral',
};
const STATUS_KEY: Readonly<Record<SandboxStatus, string>> = {
  PROVISIONING: 'setup.sandboxes.status.provisioning',
  ACTIVE: 'setup.sandboxes.status.active',
  FAILED: 'setup.sandboxes.status.failed',
  ARCHIVING: 'setup.sandboxes.status.archiving',
  ARCHIVED: 'setup.sandboxes.status.archived',
};

const BLOCK_MESSAGE: Readonly<Record<Exclude<ApplyBlock, null | 'no-plan' | 'stale'>, string>> = {
  blocked: 'core.packages.applyBlocked',
  unwritable: 'core.packages.applyUnwritable',
  empty: 'core.packages.applyEmpty',
  tick: 'core.packages.applyTick',
};

/** A code with its catalog message, or the code alone when the page has none. */
function CodeLine({ code, testId }: { readonly code: string; readonly testId: string }): ReactNode {
  const t = useT();
  return (
    <span className="grid gap-0.5" data-testid={testId}>
      <code className="text-xs">{code}</code>
      {isSandboxCode(code) ? <span>{t(`setup.sandboxes.code.${codeSegment(code)}`)}</span> : null}
    </span>
  );
}

/** A refusal: its code's own message, else the server's detail. */
function Refusal({
  error,
  title,
  testId,
}: {
  readonly error: unknown;
  readonly title: string;
  readonly testId: string;
}) {
  const t = useT();
  const code = refusalCode(error);
  return (
    <ErrorMessage
      title={code === null ? title : t(`setup.sandboxes.code.${codeSegment(code)}`)}
      detail={code === null && isApiError(error) ? error.detail : null}
      requestId={isApiError(error) ? error.requestId : null}
      testId={testId}
    />
  );
}

function NewSandbox({ onCreated }: { readonly onCreated: (row: Sandbox | null) => void }): ReactNode {
  const t = useT();
  const api = useApi();
  const id = useId();
  const [open, setOpen] = useState(false);
  const [draft, setDraft] = useState<CreateDraft>(EMPTY_DRAFT);
  const [failure, setFailure] = useState<CreateFailure | null>(null);
  const [busy, setBusy] = useState(false);
  const running = useRef(false);
  const close = () => {
    setOpen(false);
    setFailure(null);
    setDraft(EMPTY_DRAFT);
  };
  const submit = async (event?: FormEvent) => {
    event?.preventDefault();
    // Disabled synchronously: a double click posts once.
    if (running.current || draft.name.trim() === '') return;
    running.current = true;
    setBusy(true);
    setFailure(null);
    try {
      const answer = await api.post<{ readonly data?: unknown }>(SANDBOXES_PATH, createBody(draft));
      close();
      onCreated(readSandbox(answer.data.data));
    } catch (error) {
      setFailure(createFailure(error));
    } finally {
      running.current = false;
      setBusy(false);
    }
  };
  const message = (f: CreateFailure): string => (f.key === null ? (f.detail ?? '') : t(f.key, f.values));
  const fieldError = (field: 'name' | 'description'): string | null =>
    failure !== null && failure.field === field ? message(failure) : null;
  return (
    <>
      <Button testId="sandboxes-new" onClick={() => setOpen(true)}>
        {t('setup.sandboxes.new')}
      </Button>
      <Dialog
        open={open}
        onOpenChange={(next) => {
          if (!next) close();
        }}
        title={t('setup.sandboxes.newTitle')}
        description={t('setup.sandboxes.newDescription')}
        testId="sandboxes-new-dialog"
        footer={
          <>
            <Button variant="secondary" onClick={close} testId="sandboxes-new-cancel">
              {t('setup.sandboxes.cancel')}
            </Button>
            <Button
              disabled={busy || draft.name.trim() === ''}
              onClick={() => void submit()}
              testId="sandboxes-new-create"
            >
              {t(busy ? 'setup.sandboxes.creating' : 'setup.sandboxes.create')}
            </Button>
          </>
        }
      >
        <form className="grid gap-3" onSubmit={(event) => void submit(event)} autoComplete="off">
          <Field
            id={`${id}-name`}
            label={t('setup.sandboxes.name')}
            description={t('setup.sandboxes.nameHint')}
            error={fieldError('name')}
            required
          >
            {(aria) => (
              <Input
                {...aria}
                testId="sandboxes-new-name"
                value={draft.name}
                disabled={busy}
                onChange={(event) => setDraft({ ...draft, name: event.target.value })}
              />
            )}
          </Field>
          <Field
            id={`${id}-description`}
            label={t('setup.sandboxes.descriptionLabel')}
            error={fieldError('description')}
          >
            {(aria) => (
              <Textarea
                {...aria}
                testId="sandboxes-new-description"
                value={draft.description}
                maxLength={500}
                disabled={busy}
                onChange={(event) => setDraft({ ...draft, description: event.target.value })}
              />
            )}
          </Field>
          <div className="grid gap-1">
            <div className="flex items-center gap-2">
              <Checkbox
                id={`${id}-copy`}
                testId="sandboxes-new-copy-config"
                checked={draft.copyConfig}
                disabled={busy}
                aria-describedby={`${id}-copy-hint`}
                onCheckedChange={(checked) => setDraft({ ...draft, copyConfig: checked === true })}
              />
              <Label htmlFor={`${id}-copy`}>{t('setup.sandboxes.copyConfig')}</Label>
            </div>
            <p id={`${id}-copy-hint`} className="text-muted-fg text-xs">
              {t('setup.sandboxes.copyConfigHint')}
            </p>
          </div>
          {failure === null || failure.field !== null ? null : (
            <ErrorMessage
              title={failure.key === null ? t('setup.sandboxes.createFailed') : t(failure.key, failure.values)}
              detail={failure.key === null ? failure.detail : null}
              requestId={failure.requestId}
              testId="sandboxes-new-error"
            />
          )}
        </form>
      </Dialog>
    </>
  );
}

type RefreshState =
  | { readonly kind: 'planning' }
  | { readonly kind: 'plan'; readonly refresh: RefreshPlan; readonly changed: boolean }
  | { readonly kind: 'plan-failed'; readonly error: unknown };

/** A refresh of one sandbox: the plan first, then the apply of that plan (→ Refresh). */
function RefreshPanel({
  row,
  onClose,
  onApplied,
}: {
  readonly row: Sandbox;
  readonly onClose: () => void;
  readonly onApplied: (noChanges: boolean) => void;
}): ReactNode {
  const t = useT();
  const api = useApi();
  const id = useId();
  const [state, setState] = useState<RefreshState>({ kind: 'planning' });
  const [ticked, setTicked] = useState(false);
  const [applying, setApplying] = useState(false);
  const [applyError, setApplyError] = useState<unknown>(null);
  const running = useRef(false);

  const plan = async (changed: boolean) => {
    setState({ kind: 'planning' });
    setTicked(false);
    try {
      const answer = await api.post<{ readonly data?: JsonApiResource }>(sandboxActionPath(row.id, 'refresh-plans'), {
        data: { type: SANDBOX_REFRESH_PLANS },
      });
      const refresh = readRefreshPlan(answer.data.data?.attributes);
      setState(refresh === null ? { kind: 'plan-failed', error: null } : { kind: 'plan', refresh, changed });
    } catch (error) {
      setState({ kind: 'plan-failed', error });
    }
  };

  // One plan per opened panel; a new row is a new panel (its `key`).
  // biome-ignore lint/correctness/useExhaustiveDependencies: plans once on open
  useEffect(() => {
    void plan(false);
  }, []);

  const apply = async (refresh: RefreshPlan) => {
    if (running.current) return;
    running.current = true;
    setApplying(true);
    setApplyError(null);
    try {
      const answer = await api.post<{ readonly data?: unknown; readonly meta?: Readonly<Record<string, unknown>> }>(
        sandboxActionPath(row.id, 'refreshes'),
        refreshBody(refresh.plan, ticked),
      );
      onApplied(answer.data.data === null && answer.data.meta?.outcome === 'no-changes');
    } catch (error) {
      if (isStale(error)) {
        await plan(true);
      } else {
        setApplyError(error);
      }
    } finally {
      running.current = false;
      setApplying(false);
    }
  };

  let body: ReactNode;
  if (state.kind === 'planning') {
    body = <Skeleton testId="sandboxes-refresh-planning" />;
  } else if (state.kind === 'plan-failed') {
    body = (
      <Refusal error={state.error} title={t('setup.sandboxes.planFailed')} testId="sandboxes-refresh-plan-error" />
    );
  } else {
    const { refresh } = state;
    const block = applyBlock(refresh.plan, false, ticked);
    body = (
      <div className="grid gap-4">
        {state.changed ? (
          <p role="status" className="text-sm" data-testid="sandboxes-plan-changed">
            {t('setup.sandboxes.planChanged')}
          </p>
        ) : null}
        <PlanView plan={refresh.plan} prefix="sandboxes" emptyMessage={t('setup.sandboxes.planEmpty')}>
          {refresh.plan.touchesAdministrators ? (
            <p className="text-sm text-warning" data-testid="sandboxes-touches-administrators">
              {t('setup.sandboxes.touchesAdministrators')}
            </p>
          ) : null}
          {refresh.plan.access.length === 0 ? null : (
            <Section title={t('setup.sandboxes.access')}>
              <ul data-testid="sandboxes-access" className="flex flex-col gap-1 text-sm">
                {refresh.plan.access.map((entry) => (
                  <li key={`${entry.change} ${entry.type} ${entry.key}`}>
                    <Badge tone={entry.widens ? 'danger' : 'neutral'}>{entry.change}</Badge> {entry.type} {entry.key}
                    {entry.widens ? ` ${t('setup.sandboxes.widens')}` : null}
                    {entry.attributes.length === 0 ? null : ` (${entry.attributes.join(', ')})`}
                  </li>
                ))}
              </ul>
            </Section>
          )}
          {refresh.rebound.length === 0 ? null : (
            <Section title={t('setup.sandboxes.rebound')}>
              <p className="text-muted-fg text-sm">{t('setup.sandboxes.reboundHint')}</p>
              <ul data-testid="sandboxes-rebound" className="flex flex-col gap-1 text-sm">
                {refresh.rebound.map((entry) => (
                  <li key={`${entry.type} ${entry.key} ${entry.path}`}>
                    {entry.type} {entry.key} <code className="text-xs">{entry.path}</code>
                  </li>
                ))}
              </ul>
            </Section>
          )}
          {refresh.excludedTypes.length === 0 && refresh.excludedSettings.length === 0 ? null : (
            <dl className="grid grid-cols-[max-content_1fr] gap-x-3 gap-y-1 text-sm" data-testid="sandboxes-excluded">
              <dt>{t('setup.sandboxes.excludedTypes')}</dt>
              <dd className="font-mono">{refresh.excludedTypes.join(', ')}</dd>
              <dt>{t('setup.sandboxes.excludedSettings')}</dt>
              <dd className="font-mono">{refresh.excludedSettings.join(', ')}</dd>
            </dl>
          )}
        </PlanView>
        {refresh.plan.destructive.length === 0 ? null : (
          <div className="flex items-center gap-2">
            <Checkbox
              id={`${id}-tick`}
              testId="sandboxes-destructive-tick"
              checked={ticked}
              onCheckedChange={(value) => setTicked(value === true)}
            />
            <Label htmlFor={`${id}-tick`}>{t('setup.sandboxes.tick')}</Label>
          </div>
        )}
        <div className="flex flex-wrap items-center gap-3">
          <Button testId="sandboxes-apply" disabled={block !== null || applying} onClick={() => void apply(refresh)}>
            {t(applying ? 'setup.sandboxes.applying' : 'setup.sandboxes.apply')}
          </Button>
          {block === null || block === 'no-plan' || block === 'stale' ? null : (
            <span data-testid="sandboxes-apply-block" className="text-muted-fg text-sm">
              {t(BLOCK_MESSAGE[block])}
            </span>
          )}
        </div>
        {applyError === null ? null : (
          <Refusal error={applyError} title={t('setup.sandboxes.applyFailed')} testId="sandboxes-apply-error" />
        )}
      </div>
    );
  }
  return (
    <Section title={t('setup.sandboxes.refreshTitle')} testId="sandboxes-refresh">
      <p className="break-all font-medium font-mono text-sm" data-testid="sandboxes-refresh-target">
        {row.slug}
      </p>
      <p className="text-muted-fg text-sm">{t('setup.sandboxes.refreshHint')}</p>
      {body}
      <div>
        <Button variant="secondary" onClick={onClose} testId="sandboxes-refresh-close">
          {t('setup.sandboxes.close')}
        </Button>
      </div>
    </Section>
  );
}

export function Sandboxes(_: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const queries = useQueryClient();
  const permissions = usePermissions();
  const manage = permissions.systemPermissions.MANAGE_SANDBOXES === true;
  const [page, setPage] = useState(1);
  const [refreshing, setRefreshing] = useState<Sandbox | null>(null);
  const [archiving, setArchiving] = useState<Sandbox | null>(null);
  const [notice, setNotice] = useState<string | null>(null);
  const me = useQuery({
    queryKey: ['kn.sandboxes', 'me', api.slug],
    queryFn: async ({ signal }) => {
      const answer = await api.get<{ readonly data: { readonly id?: unknown } }>('/api/me', { signal });
      return typeof answer.data.data.id === 'string' ? answer.data.data.id : null;
    },
    staleTime: Number.POSITIVE_INFINITY,
  });
  const userId = me.data ?? null;
  const list = useQuery({
    queryKey: sandboxesKey(api.slug, page),
    queryFn: async ({ signal }): Promise<SandboxPage> => {
      const answer = await api.get<{ readonly data?: unknown[]; readonly links?: { readonly next?: string | null } }>(
        SANDBOXES_PATH,
        { signal, query: { 'page[number]': String(page), 'page[size]': String(PAGE_SIZE) } },
      );
      return {
        rows: (answer.data.data ?? []).map(readSandbox).filter((row) => row !== null),
        hasNext: typeof answer.data.links?.next === 'string',
      };
    },
    refetchInterval: (query) => pollDelay(query.state.data?.rows),
  });
  const reload = () => void queries.invalidateQueries({ queryKey: sandboxesKey(api.slug) });
  const rows = list.data?.rows ?? [];
  return (
    <Page testId="sandboxes">
      <PageHeader title={t('setup.sandboxes.title')} description={t('setup.sandboxes.description')} />
      {manage ? (
        <div>
          <NewSandbox
            onCreated={() => {
              setPage(1);
              setNotice('setup.sandboxes.created');
              reload();
            }}
          />
        </div>
      ) : null}
      {notice === null ? null : (
        <p role="status" className="text-sm" data-testid="sandboxes-notice">
          {t(notice)}
        </p>
      )}
      <Section title={t('setup.sandboxes.list')} testId="sandboxes-list">
        {list.isPending ? <Skeleton /> : null}
        {list.isError ? (
          <ErrorMessage
            title={t('setup.sandboxes.loadError')}
            onRetry={() => void list.refetch()}
            testId="sandboxes-error"
          />
        ) : null}
        {list.data !== undefined && rows.length === 0 ? (
          <EmptyState title={t('setup.sandboxes.empty')} testId="sandboxes-empty" />
        ) : null}
        {rows.length === 0 ? null : (
          <Table aria-label={t('setup.sandboxes.list')} testId="sandboxes-table">
            <thead>
              <TableRow>
                <TableHeaderCell>{t('setup.sandboxes.name')}</TableHeaderCell>
                <TableHeaderCell>{t('setup.sandboxes.slug')}</TableHeaderCell>
                <TableHeaderCell>{t('setup.sandboxes.statusLabel')}</TableHeaderCell>
                <TableHeaderCell>{t('setup.sandboxes.lastAppliedAt')}</TableHeaderCell>
                <TableHeaderCell>{t('setup.sandboxes.actions')}</TableHeaderCell>
              </TableRow>
            </thead>
            <tbody>
              {rows.map((row) => (
                <TableRow key={row.id} testId={`sandboxes-row-${row.name}`} data-id={row.id} data-status={row.status}>
                  <TableCell>
                    {row.name}
                    {row.description === null ? null : <div className="text-muted-fg text-xs">{row.description}</div>}
                  </TableCell>
                  <TableCell>
                    <span className="break-all font-mono">{row.slug}</span>
                  </TableCell>
                  <TableCell>
                    <Badge tone={STATUS_TONE[row.status]}>{t(STATUS_KEY[row.status])}</Badge>
                    {row.failure === null ? null : <CodeLine code={row.failure.code} testId="sandboxes-failure" />}
                  </TableCell>
                  <TableCell>{when(row.lastAppliedAt)}</TableCell>
                  <TableCell>
                    {manage ? (
                      <div className="flex flex-wrap gap-2">
                        {mayRefresh(row, userId) ? (
                          <Button
                            size="sm"
                            variant="secondary"
                            testId="sandboxes-refresh-open"
                            onClick={() => {
                              setNotice(null);
                              setRefreshing(row);
                            }}
                          >
                            {t('setup.sandboxes.refresh')}
                          </Button>
                        ) : null}
                        {mayArchive(row) ? (
                          <Button
                            size="sm"
                            variant="secondary"
                            testId="sandboxes-archive-open"
                            onClick={() => {
                              setNotice(null);
                              setArchiving(row);
                            }}
                          >
                            {t('setup.sandboxes.archive')}
                          </Button>
                        ) : null}
                      </div>
                    ) : null}
                  </TableCell>
                </TableRow>
              ))}
            </tbody>
          </Table>
        )}
        <div className="flex gap-2">
          <Button variant="secondary" size="sm" disabled={page === 1} onClick={() => setPage(page - 1)}>
            {t('setup.sandboxes.previous')}
          </Button>
          <Button
            variant="secondary"
            size="sm"
            disabled={list.data?.hasNext !== true}
            onClick={() => setPage(page + 1)}
          >
            {t('setup.sandboxes.next')}
          </Button>
        </div>
      </Section>
      {refreshing === null ? null : (
        <RefreshPanel
          key={refreshing.id}
          row={refreshing}
          onClose={() => setRefreshing(null)}
          onApplied={(noChanges) => {
            setRefreshing(null);
            setNotice(noChanges ? 'setup.sandboxes.noChanges' : 'setup.sandboxes.refreshed');
            reload();
          }}
        />
      )}
      <PrivilegedConfirm
        open={archiving !== null}
        onOpenChange={(open) => {
          if (!open) setArchiving(null);
        }}
        title={t('setup.sandboxes.archiveTitle')}
        description={t('setup.sandboxes.archiveDescription')}
        target={archiving?.slug ?? ''}
        confirmLabel={t('setup.sandboxes.archive')}
        testIds={{
          dialog: 'sandboxes-archive-dialog',
          target: 'sandboxes-archive-target',
          confirm: 'sandboxes-archive-confirm',
        }}
        renderError={(error) => {
          const code = refusalCode(error);
          return code === null ? null : (
            <ErrorMessage title={t(`setup.sandboxes.code.${codeSegment(code)}`)} testId="sandboxes-archive-error" />
          );
        }}
        onConfirm={async () => {
          if (archiving === null) return;
          await api.post(sandboxActionPath(archiving.id, 'archives'), { data: { type: SANDBOX_ARCHIVES } });
        }}
        onDone={() => {
          setNotice('setup.sandboxes.archiving');
          reload();
        }}
      />
    </Page>
  );
}
