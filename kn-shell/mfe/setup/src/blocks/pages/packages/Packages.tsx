// `kn.packages` (kn-dev spec p2/36 R23, R24, C6): bundles in the browser. A picked
// `*.kn-bundle.tgz` is read by `@kn/sdk`'s `readBundle` (limits, regular files only, the closed
// manifest), planned (`POST /api/admin/config/plans`, always a merge) and shown with destructive
// steps and the tenant's kept changes apart from the rest. A destructive plan needs the explicit
// tick; an apply (`POST /api/admin/config/applies`) is never sent while the plan is stale (the file
// or the seed choice changed since, or the server answered `PLAN_STALE`) or blocked. A seed failure
// after the config committed shows as the error it is, and the history (`GET
// /api/admin/config/applies`) shows the row with its actor. Export calls `config-exports` and packs a
// sealed bundle with no seeds in the browser. Needs `VIEW_SETUP` to plan and `CUSTOMIZE_APPLICATION`
// to apply; the server refuses a bundle while `config.managed-by-git` is `block`.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import {
  BUNDLE_MAX_UNPACKED_BYTES,
  type BundleManifest,
  isApiError,
  type JsonApiResource,
  packBundle,
  type ReadBundle,
  readBundle,
} from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import {
  Badge,
  Button,
  Checkbox,
  EmptyState,
  ErrorMessage,
  Input,
  Label,
  PageHeader,
  Section,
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
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useId, useState } from 'react';
import { type ApplyBlock, applyBlock, type PackagePlan, type PlanStep, readApply, readPlan } from './model.ts';

const PLANS: `/api/${string}` = '/api/admin/config/plans';
const APPLIES: `/api/${string}` = '/api/admin/config/applies';
const EXPORTS: `/api/${string}` = '/api/admin/config/exports';

const appliesKey = (slug: string) => [...recordKeys.all(slug), 'config-applies'] as const;

const environmentOf = (value: unknown): string =>
  typeof value === 'string' && /^[a-z][a-z0-9-]{0,62}$/.test(value) ? value : 'default';

const detailOf = (error: unknown, fallback: string): string =>
  isApiError(error) ? (error.detail ?? error.errors[0]?.code ?? fallback) : fallback;

const BLOCK_MESSAGE: Readonly<Record<Exclude<ApplyBlock, null>, string>> = {
  'no-plan': 'core.packages.applyNoPlan',
  stale: 'core.packages.applyStale',
  blocked: 'core.packages.applyBlocked',
  unwritable: 'core.packages.applyUnwritable',
  empty: 'core.packages.applyEmpty',
  tick: 'core.packages.applyTick',
};

function StepList({ steps, testId }: { readonly steps: readonly PlanStep[]; readonly testId: string }): ReactNode {
  return (
    <ul data-testid={testId} className="flex flex-col gap-1 text-sm">
      {steps.map((step) => (
        <li key={`${step.type} ${step.key}`} data-testid={`${testId}-${step.type}-${step.key}`}>
          <Badge tone={step.destructive ? 'danger' : 'neutral'}>{step.action}</Badge> {step.type} {step.key}
        </li>
      ))}
    </ul>
  );
}

function PlanView({ plan }: { readonly plan: PackagePlan }): ReactNode {
  const t = useT();
  return (
    <div data-testid="packages-plan" className="flex flex-col gap-4">
      {plan.bundle === null ? null : (
        <p data-testid="packages-plan-bundle" className="text-sm">
          {t('core.packages.planBundle', {
            name: plan.bundle.name,
            version: plan.bundle.version,
            installed: plan.bundle.installedVersion ?? t('core.packages.notInstalled'),
          })}{' '}
          {t('core.packages.planSeed', {
            create: plan.bundle.seed.create,
            keep: plan.bundle.seed.keep,
            keepDeleted: plan.bundle.seed.keepDeleted,
          })}
        </p>
      )}
      {plan.empty ? <p data-testid="packages-plan-empty">{t('core.packages.planEmpty')}</p> : null}
      {plan.destructive.length === 0 ? null : (
        <Section title={t('core.packages.destructive')}>
          <StepList steps={plan.destructive} testId="packages-destructive" />
        </Section>
      )}
      {plan.conflicts.length === 0 ? null : (
        <Section title={t('core.packages.conflicts')}>
          <StepList steps={plan.conflicts} testId="packages-conflicts" />
        </Section>
      )}
      {plan.steps.length === 0 ? null : (
        <Section title={t('core.packages.steps')}>
          <StepList steps={plan.steps} testId="packages-steps" />
        </Section>
      )}
      {[...plan.blocked, ...plan.unwritable].length === 0 ? null : (
        <ul data-testid="packages-blocked" className="flex flex-col gap-1 text-danger text-sm">
          {plan.blocked.map((ref) => (
            <li key={`b ${ref}`}>{t('core.packages.blockedItem', { item: ref })}</li>
          ))}
          {plan.unwritable.map((ref) => (
            <li key={`u ${ref}`}>{t('core.packages.unwritableItem', { item: ref })}</li>
          ))}
        </ul>
      )}
    </div>
  );
}

function History(): ReactNode {
  const t = useT();
  const client = useApi();
  const applies = useQuery({
    queryKey: appliesKey(client.slug),
    queryFn: async ({ signal }) => {
      // Core answers newest first and supports no `sort` here: asking for one is a 400.
      const answer = await client.get<{ data?: unknown[] }>(APPLIES, { signal });
      return (answer.data.data ?? []).map(readApply).filter((row) => row !== null);
    },
  });
  if (applies.isPending) {
    return <Skeleton className="h-24" />;
  }
  if (applies.isError) {
    return <ErrorMessage>{detailOf(applies.error, t('core.packages.historyFailed'))}</ErrorMessage>;
  }
  if (applies.data.length === 0) {
    return <EmptyState testId="packages-history-empty" title={t('core.packages.historyEmpty')} />;
  }
  return (
    <Table testId="packages-history">
      <TableHead>
        <TableRow>
          <TableHeaderCell>{t('core.packages.startedAt')}</TableHeaderCell>
          <TableHeaderCell>{t('core.packages.bundle')}</TableHeaderCell>
          <TableHeaderCell>{t('core.packages.outcome')}</TableHeaderCell>
          <TableHeaderCell>{t('core.packages.actor')}</TableHeaderCell>
        </TableRow>
      </TableHead>
      <TableBody>
        {applies.data.map((row) => (
          <TableRow key={row.id} testId={`packages-history-${row.id}`}>
            <TableCell>{row.startedAt === '' ? '' : new Date(row.startedAt).toLocaleString()}</TableCell>
            <TableCell>{row.bundle ?? ''}</TableCell>
            <TableCell>
              <Badge tone={row.outcome === 'applied' ? 'success' : 'danger'}>{row.outcome}</Badge>
              {row.errorCode === null ? null : ` ${row.errorCode}`}
            </TableCell>
            <TableCell>{row.actorId ?? ''}</TableCell>
          </TableRow>
        ))}
      </TableBody>
    </Table>
  );
}

/** Downloads `bytes` as `name` through an object URL. */
function download(bytes: Uint8Array, name: string): void {
  const url = URL.createObjectURL(new Blob([bytes as BlobPart], { type: 'application/gzip' }));
  const link = document.createElement('a');
  link.href = url;
  link.download = name;
  link.click();
  URL.revokeObjectURL(url);
}

function Export({ environment }: { readonly environment: string }): ReactNode {
  const t = useT();
  const client = useApi();
  const nameId = useId();
  const versionId = useId();
  const [name, setName] = useState('');
  const [version, setVersion] = useState('1.0.0');
  const run = useMutation({
    mutationFn: async () => {
      const answer = await client.post<{ data?: { attributes?: { files?: { path: string; content: string }[] } } }>(
        EXPORTS,
        { data: { type: 'config-exports', attributes: { environment } } },
      );
      const files = answer.data.data?.attributes?.files ?? [];
      const manifest: BundleManifest = { formatVersion: 1, name, version, title: name, requires: {} };
      return packBundle(manifest, files);
    },
    onSuccess: (bytes) => {
      download(bytes, `${name}-${version}.kn-bundle.tgz`);
      toast(t('core.packages.exported'), 'success');
    },
    onError: (error) => toast(error instanceof Error ? error.message : t('core.packages.exportFailed'), 'danger'),
  });
  return (
    <div className="flex flex-wrap items-end gap-3">
      <div className="flex flex-col gap-1">
        <Label htmlFor={nameId}>{t('core.packages.exportName')}</Label>
        <Input id={nameId} testId="packages-export-name" value={name} onChange={(e) => setName(e.target.value)} />
      </div>
      <div className="flex flex-col gap-1">
        <Label htmlFor={versionId}>{t('core.packages.exportVersion')}</Label>
        <Input
          id={versionId}
          testId="packages-export-version"
          value={version}
          onChange={(e) => setVersion(e.target.value)}
        />
      </div>
      <Button
        testId="packages-export"
        variant="secondary"
        disabled={name === '' || version === '' || run.isPending}
        onClick={() => run.mutate()}
      >
        {t('core.packages.export')}
      </Button>
    </div>
  );
}

export function Packages({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const environment = environmentOf(props.environment);
  const fileId = useId();
  const [file, setFile] = useState<File | null>(null);
  const [seed, setSeed] = useState(true);
  const [ticked, setTicked] = useState(false);
  const [planned, setPlanned] = useState<{
    readonly plan: PackagePlan;
    readonly read: ReadBundle;
    readonly file: File;
    readonly seed: boolean;
  } | null>(null);
  const [serverStale, setServerStale] = useState(false);
  const [result, setResult] = useState<{ readonly ok: boolean; readonly text: string } | null>(null);

  const plan = useMutation({
    mutationFn: async ({ picked, withSeed }: { readonly picked: File; readonly withSeed: boolean }) => {
      // A file larger than any bundle is refused before it is read into memory.
      if (picked.size > BUNDLE_MAX_UNPACKED_BYTES) {
        throw new Error(t('core.packages.tooLarge'));
      }
      const read = await readBundle(new Uint8Array(await picked.arrayBuffer()), { environment, noSeed: !withSeed });
      const answer = await client.post<{ data?: JsonApiResource }>(PLANS, {
        data: { type: 'config-plans', attributes: { files: read.files, environment, bundle: read.bundle } },
      });
      const parsed = readPlan(answer.data.data?.attributes);
      if (parsed === null) {
        throw new Error(t('core.packages.planFailed'));
      }
      return { plan: parsed, read, file: picked, seed: withSeed };
    },
    onMutate: () => {
      setPlanned(null);
      setTicked(false);
      setServerStale(false);
      setResult(null);
    },
    onSuccess: setPlanned,
  });

  const apply = useMutation({
    mutationFn: async (current: NonNullable<typeof planned>) => {
      const answer = await client.post<{ data?: JsonApiResource; meta?: Record<string, unknown> }>(APPLIES, {
        data: {
          type: 'config-applies',
          attributes: {
            files: current.read.files,
            environment: current.plan.environment,
            mode: current.plan.mode,
            planDigest: current.plan.digest,
            touchesAdministrators: current.plan.touchesAdministrators,
            allowDestructive: current.plan.destructive.length > 0,
            bundle: current.read.bundle,
          },
        },
      });
      return answer.data;
    },
    onSuccess: (document) => {
      const meta = document.meta ?? {};
      const error = meta.error as { code?: string; detail?: string } | undefined;
      if (meta.outcome === 'seed-failed') {
        setResult({
          ok: false,
          text: t('core.packages.seedFailed', { code: error?.code ?? '', detail: error?.detail ?? '' }),
        });
      } else if (meta.outcome === 'no-changes') {
        setResult({ ok: true, text: t('core.packages.noChanges') });
      } else {
        setResult({ ok: true, text: t('core.packages.applied') });
      }
      setPlanned(null);
      void queries.invalidateQueries({ queryKey: appliesKey(client.slug) });
    },
    onError: (error) => {
      if (isApiError(error) && error.errors[0]?.code === 'PLAN_STALE') {
        setServerStale(true);
      }
      setResult({ ok: false, text: detailOf(error, t('core.packages.applyFailed')) });
      void queries.invalidateQueries({ queryKey: appliesKey(client.slug) });
    },
  });

  const stale = planned !== null && (serverStale || planned.file !== file || planned.seed !== seed);
  const block = applyBlock(planned?.plan ?? null, stale, ticked);

  return (
    <div data-testid="packages-page" className="flex flex-col gap-4 p-4">
      <PageHeader title={t('core.packages.title')} description={t('core.packages.description')} />
      <Section title={t('core.packages.install')}>
        <div className="flex flex-col gap-3">
          <div className="flex flex-col gap-1">
            <Label htmlFor={fileId}>{t('core.packages.file')}</Label>
            <input
              id={fileId}
              data-testid="packages-file"
              type="file"
              accept=".tgz,application/gzip"
              onChange={(event) => setFile(event.target.files?.[0] ?? null)}
            />
          </div>
          <div className="flex items-center gap-2">
            <Checkbox
              id={`${fileId}-seed`}
              testId="packages-seed"
              checked={seed}
              onCheckedChange={(value) => setSeed(value === true)}
            />
            <Label htmlFor={`${fileId}-seed`}>{t('core.packages.seed')}</Label>
          </div>
          <div>
            <Button
              testId="packages-plan-button"
              disabled={file === null || plan.isPending}
              onClick={() => file !== null && plan.mutate({ picked: file, withSeed: seed })}
            >
              {t('core.packages.plan')}
            </Button>
          </div>
          {plan.isError ? (
            <ErrorMessage testId="packages-plan-error">
              {plan.error instanceof Error && !isApiError(plan.error)
                ? plan.error.message
                : detailOf(plan.error, t('core.packages.planFailed'))}
            </ErrorMessage>
          ) : null}
          {planned === null ? null : <PlanView plan={planned.plan} />}
          {planned !== null && planned.plan.destructive.length > 0 ? (
            <div className="flex items-center gap-2">
              <Checkbox
                id={`${fileId}-tick`}
                testId="packages-destructive-tick"
                checked={ticked}
                onCheckedChange={(value) => setTicked(value === true)}
              />
              <Label htmlFor={`${fileId}-tick`}>{t('core.packages.tick')}</Label>
            </div>
          ) : null}
          {planned === null ? null : (
            <div className="flex flex-wrap items-center gap-3">
              <Button
                testId="packages-apply"
                disabled={block !== null || apply.isPending}
                onClick={() => planned !== null && apply.mutate(planned)}
              >
                {t('core.packages.apply')}
              </Button>
              {block === null || block === 'no-plan' ? null : (
                <span data-testid="packages-apply-block" className="text-muted-fg text-sm">
                  {t(BLOCK_MESSAGE[block])}
                </span>
              )}
            </div>
          )}
          {result === null ? null : result.ok ? (
            <p data-testid="packages-result" role="status" className="text-sm">
              {result.text}
            </p>
          ) : (
            <ErrorMessage testId="packages-result-error">{result.text}</ErrorMessage>
          )}
        </div>
      </Section>
      <Section title={t('core.packages.exportTitle')}>
        <Export environment={environment} />
      </Section>
      <Section title={t('core.packages.history')}>
        <History />
      </Section>
    </div>
  );
}
