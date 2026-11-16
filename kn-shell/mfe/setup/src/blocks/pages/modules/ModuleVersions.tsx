// `kn.module-versions` (kn-dev spec p4/09 C8): the module versions of one store, `scope: tenant`
// (`/api/module-versions`: the tenant's own versions and the registry's) or `scope: platform`
// (`/api/admin/module-versions`, the registry), grouped by module id, newest version first. Its form
// fetches or registers a version by its manifest URL; a refusal shows at its field in the server's
// words. On the tenant scope a fetched version opens its install plan, and each version offers
// Install, Upgrade or an installed badge by the tenant's installs. Delete, Withdraw and Restore each
// confirm with the module id and version (spec p2/41 R19), and a distribution version has none.
// `scope: platform` grants nothing: its routes answer only a platform admin (spec C18).
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { fetchAllPages, isApiError } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import { Badge, Button, buttonVariants, EmptyState, ErrorMessage, Field, Input, Section, Skeleton, useT } from '@kn/ui';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useId, useState } from 'react';
import { MODULE_VERSIONS, MODULE_VERSIONS_PATH, REGISTRY_VERSIONS_PATH, TENANT_MODULES_PATH } from '../../../api.ts';
import { PrivilegedConfirm } from '../confirm.tsx';
import { routeOf } from '../props.ts';
import {
  detailOf,
  groupVersions,
  isObject,
  type Json,
  type ModuleVersion,
  readInstall,
  readVersion,
  str,
  versionChoice,
} from './model.ts';

type Scope = 'tenant' | 'platform';

const versionsKey = (slug: string, scope: Scope) => [...recordKeys.all(slug), MODULE_VERSIONS, scope] as const;

/** One line per error of a refused fetch, by field: the server's words, with what its `meta` adds. */
export interface FetchRefusal {
  readonly url: readonly string[];
  readonly sha256: readonly string[];
}

const REASON_KEYS: Readonly<Record<string, string>> = {
  CONNECT: 'setup.modules.versions.reason.connect',
  TLS: 'setup.modules.versions.reason.tls',
  TIMEOUT: 'setup.modules.versions.reason.timeout',
  STATUS: 'setup.modules.versions.reason.status',
  REDIRECT: 'setup.modules.versions.reason.redirect',
  TOO_LARGE: 'setup.modules.versions.reason.tooLarge',
  BLOCKED: 'setup.modules.versions.reason.blocked',
};

export function fetchRefusal(
  error: unknown,
  t: (key: string, vars?: Record<string, string | number>) => string,
): FetchRefusal {
  const url: string[] = [];
  const sha256: string[] = [];
  if (!isApiError(error)) {
    return { url: [t('setup.modules.versions.fetchFailed')], sha256 };
  }
  for (const item of error.errors) {
    const meta: Json = isObject(item.meta) ? item.meta : {};
    const pointer = item.source?.pointer ?? '';
    const detail = item.detail ?? item.code ?? t('setup.modules.versions.fetchFailed');
    const at = pointer.endsWith('/sha256') ? sha256 : url;
    if (item.code === 'MODULE_FETCH_FAILED') {
      const reason = str(meta.reason) ?? '';
      const words = Object.hasOwn(REASON_KEYS, reason) ? t(REASON_KEYS[reason] as string) : reason;
      const status = typeof meta.status === 'number' ? ` ${String(meta.status)}` : '';
      const file = str(meta.file);
      at.push(`${detail}: ${words}${status}${file === null ? '' : ` (${file})`}`);
    } else if (item.code === 'MODULE_DIGEST_MISMATCH') {
      const expected = str(meta.expected) ?? '';
      const actual = str(meta.actual) ?? '';
      at.push(`${detail}: ${t('setup.modules.versions.digests', { expected, actual })}`);
    } else if (item.code === 'INVALID_MANIFEST') {
      const where = typeof meta.pointer === 'string' ? meta.pointer : '';
      at.push(where === '' ? detail : `${where}: ${detail}`);
    } else {
      at.push(detail);
    }
  }
  return { url: url.length === 0 && sha256.length === 0 ? [t('setup.modules.versions.fetchFailed')] : url, sha256 };
}

type Pending = {
  readonly kind: 'delete' | 'withdraw' | 'restore';
  readonly version: ModuleVersion;
};

export function ModuleVersions({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const permissions = usePermissions();
  const scope: Scope = props.scope === 'platform' ? 'platform' : 'tenant';
  const routes = isObject(props.routes) ? props.routes : {};
  const installRoute = routeOf(routes.install);
  const upgradeRoute = routeOf(routes.upgrade);
  const versionRoute = routeOf(routes.version);
  const base = scope === 'platform' ? REGISTRY_VERSIONS_PATH : MODULE_VERSIONS_PATH;
  const mayWrite =
    scope === 'platform'
      ? permissions.systemPermissions.MANAGE_TENANTS === true
      : permissions.systemPermissions.MANAGE_MODULES === true;
  const urlId = useId();
  const shaId = useId();
  const [url, setUrl] = useState('');
  const [sha256, setSha256] = useState('');
  const [refusal, setRefusal] = useState<FetchRefusal | null>(null);
  const [disclosure, setDisclosure] = useState<string | null>(null);
  const [pending, setPending] = useState<Pending | null>(null);

  const versions = useQuery({
    queryKey: versionsKey(client.slug, scope),
    queryFn: async ({ signal }) =>
      (await fetchAllPages<unknown>(client, base, undefined, { signal })).map(readVersion).filter((v) => v !== null),
  });
  const installs = useQuery({
    queryKey: [...recordKeys.all(client.slug), 'tenant-module-installs'],
    enabled: scope === 'tenant',
    queryFn: async ({ signal }) => {
      const rows = (await fetchAllPages<unknown>(client, TENANT_MODULES_PATH, undefined, { signal }))
        .map(readInstall)
        .filter((row) => row !== null);
      return new Map(rows.map((row) => [row.moduleId, { version: row.version, id: row.id }]));
    },
  });

  const fetchVersion = useMutation({
    mutationFn: async () => {
      const attributes = sha256.trim() === '' ? { url: url.trim() } : { url: url.trim(), sha256: sha256.trim() };
      const answer = await client.post<{ data?: unknown; meta?: unknown }>(base, {
        data: { type: MODULE_VERSIONS, attributes },
      });
      return answer.data;
    },
    onMutate: () => {
      setRefusal(null);
      setDisclosure(null);
    },
    onSuccess: (document) => {
      const stored = readVersion(document.data);
      const meta = isObject(document.meta) ? document.meta : {};
      setDisclosure(str(meta.disclosure));
      setUrl('');
      setSha256('');
      void queries.invalidateQueries({ queryKey: versionsKey(client.slug, scope) });
      if (scope === 'tenant' && stored !== null && installRoute !== undefined && navigation.has(installRoute)) {
        navigation.navigate(installRoute, { version: stored.id });
      }
    },
    onError: (error) => setRefusal(fetchRefusal(error, t)),
  });

  async function act(current: Pending): Promise<void> {
    const path: `/api/${string}` = `${base}/${current.version.id}`;
    if (current.kind === 'delete') {
      await client.delete(path);
    } else {
      await client.patch(path, {
        data: { type: MODULE_VERSIONS, id: current.version.id, attributes: { withdrawn: current.kind === 'withdraw' } },
      });
    }
    await queries.invalidateQueries({ queryKey: versionsKey(client.slug, scope) });
  }

  const installed = new Map([...(installs.data ?? new Map())].map(([moduleId, row]) => [moduleId, row.version]));
  const groups = groupVersions(versions.data ?? []);

  function controls(version: ModuleVersion): ReactNode {
    const id = `module-version-${version.id}`;
    const distribution = version.origin === 'distribution';
    if (scope === 'platform') {
      return (
        <>
          {version.withdrawn ? (
            <Badge tone="warning" testId={`${id}-withdrawn`}>
              {t('setup.modules.versions.withdrawn')}
            </Badge>
          ) : null}
          {!mayWrite || distribution ? null : (
            <>
              <Button
                size="sm"
                variant="secondary"
                testId={version.withdrawn ? `${id}-restore` : `${id}-withdraw`}
                onClick={() => setPending({ kind: version.withdrawn ? 'restore' : 'withdraw', version })}
              >
                {t(version.withdrawn ? 'setup.modules.versions.restore' : 'setup.modules.versions.withdraw')}
              </Button>
              <Button
                size="sm"
                variant="danger"
                testId={`${id}-delete`}
                onClick={() => setPending({ kind: 'delete', version })}
              >
                {t('setup.modules.versions.delete')}
              </Button>
            </>
          )}
        </>
      );
    }
    const choice = installs.data === undefined ? null : versionChoice(version, installed);
    const install = installs.data?.get(version.moduleId);
    return (
      <>
        {choice === 'installed' ? (
          <Badge tone="success" testId={`${id}-installed`}>
            {t('setup.modules.versions.installed')}
          </Badge>
        ) : null}
        {choice === 'install' && installRoute !== undefined && navigation.has(installRoute) ? (
          <RouteLink
            route={installRoute}
            params={{ version: version.id }}
            testId={`${id}-install`}
            className={buttonVariants({ variant: 'primary', size: 'sm' })}
          >
            {t('setup.modules.versions.install')}
          </RouteLink>
        ) : null}
        {choice === 'upgrade' && install !== undefined && upgradeRoute !== undefined && navigation.has(upgradeRoute) ? (
          <RouteLink
            route={upgradeRoute}
            params={{ id: install.id, version: version.id }}
            testId={`${id}-upgrade`}
            className={buttonVariants({ variant: 'secondary', size: 'sm' })}
          >
            {t('setup.modules.versions.upgrade')}
          </RouteLink>
        ) : null}
        {mayWrite && version.source === 'tenant' && choice !== 'installed' ? (
          <Button
            size="sm"
            variant="danger"
            testId={`${id}-delete`}
            onClick={() => setPending({ kind: 'delete', version })}
          >
            {t('setup.modules.versions.delete')}
          </Button>
        ) : null}
      </>
    );
  }

  const confirmCopy: Readonly<Record<Pending['kind'], { title: string; description: string; label: string }>> = {
    delete: {
      title: t('setup.modules.versions.deleteTitle'),
      description: t('setup.modules.versions.deleteDescription'),
      label: t('setup.modules.versions.delete'),
    },
    withdraw: {
      title: t('setup.modules.versions.withdrawTitle'),
      description: t('setup.modules.versions.withdrawDescription'),
      label: t('setup.modules.versions.withdraw'),
    },
    restore: {
      title: t('setup.modules.versions.restoreTitle'),
      description: t('setup.modules.versions.restoreDescription'),
      label: t('setup.modules.versions.restore'),
    },
  };

  return (
    <div data-testid="module-versions" className="flex flex-col gap-4">
      {mayWrite ? (
        <Section title={t(scope === 'platform' ? 'setup.modules.versions.register' : 'setup.modules.versions.fetch')}>
          <form
            className="flex flex-col gap-3"
            onSubmit={(event) => {
              event.preventDefault();
              if (url.trim() !== '' && !fetchVersion.isPending) {
                fetchVersion.mutate();
              }
            }}
          >
            <Field
              id={urlId}
              label={t('setup.modules.versions.url')}
              description={t('setup.modules.versions.urlHelp')}
              error={null}
            >
              {(aria) => (
                <Input
                  {...aria}
                  testId="module-versions-url"
                  type="url"
                  value={url}
                  onChange={(event) => setUrl(event.target.value)}
                />
              )}
            </Field>
            <Field
              id={shaId}
              label={t('setup.modules.versions.sha256')}
              description={t('setup.modules.versions.sha256Help')}
              error={refusal === null || refusal.sha256.length === 0 ? null : refusal.sha256.join(' ')}
            >
              {(aria) => (
                <Input
                  {...aria}
                  testId="module-versions-sha256"
                  value={sha256}
                  onChange={(event) => setSha256(event.target.value)}
                />
              )}
            </Field>
            {refusal === null || refusal.url.length === 0 ? null : (
              <ul
                data-testid="module-versions-fetch-error"
                role="alert"
                className="flex flex-col gap-1 text-danger text-sm"
              >
                {refusal.url.map((line) => (
                  <li key={line}>{line}</li>
                ))}
              </ul>
            )}
            <div>
              <Button
                type="submit"
                testId="module-versions-fetch"
                disabled={url.trim() === '' || fetchVersion.isPending}
              >
                {t(
                  scope === 'platform' ? 'setup.modules.versions.registerButton' : 'setup.modules.versions.fetchButton',
                )}
              </Button>
            </div>
          </form>
        </Section>
      ) : null}
      {disclosure === null ? null : (
        <p data-testid="module-versions-disclosure" role="status" className="rounded border border-warning p-3 text-sm">
          {disclosure}
        </p>
      )}
      {versions.isPending ? (
        <Skeleton className="h-24" />
      ) : versions.isError ? (
        <ErrorMessage
          detail={detailOf(versions.error, t('setup.modules.versions.loadFailed'))}
          requestId={isApiError(versions.error) ? versions.error.requestId : null}
          onRetry={() => void versions.refetch()}
          retryLabel={t('ui.error.retry')}
        />
      ) : groups.length === 0 ? (
        <EmptyState testId="module-versions-empty" title={t('setup.modules.versions.empty')} />
      ) : (
        groups.map((group) => (
          <section key={group.moduleId} data-testid={`module-group-${group.moduleId}`} className="flex flex-col gap-2">
            <h3 className="font-medium font-mono text-sm">{group.moduleId}</h3>
            <ul className="flex flex-col gap-2">
              {group.versions.map((version) => (
                <li
                  key={version.id}
                  data-testid={`module-version-${version.id}`}
                  className="flex flex-wrap items-center gap-3 rounded border border-border p-3 text-sm"
                >
                  {versionRoute !== undefined && navigation.has(versionRoute) ? (
                    <RouteLink route={versionRoute} params={{ id: version.id }} className="font-medium underline">
                      {version.name}
                    </RouteLink>
                  ) : (
                    <span className="font-medium">{version.name}</span>
                  )}
                  <span className="font-mono">{version.version}</span>
                  <Badge>{version.source}</Badge>
                  <Badge>{version.origin}</Badge>
                  <Badge>{version.tier}</Badge>
                  <span className="font-mono text-muted-fg">{version.manifestSha256.slice(0, 12)}</span>
                  <span className="ml-auto flex flex-wrap items-center gap-2">{controls(version)}</span>
                </li>
              ))}
            </ul>
          </section>
        ))
      )}
      {pending === null ? null : (
        <PrivilegedConfirm
          open
          onOpenChange={(open) => {
            if (!open) {
              setPending(null);
            }
          }}
          title={confirmCopy[pending.kind].title}
          description={confirmCopy[pending.kind].description}
          confirmLabel={confirmCopy[pending.kind].label}
          tone={pending.kind === 'restore' ? 'primary' : 'danger'}
          target={`${pending.version.moduleId} ${pending.version.version}`}
          testIds={{ confirm: 'module-version-confirm' }}
          onConfirm={() => act(pending)}
          onDone={() => setPending(null)}
        />
      )}
    </div>
  );
}
