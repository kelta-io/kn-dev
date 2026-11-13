// `kn.module-header` (kn-dev spec p4/09 C11): an install's name, id, version and status, with its
// lifecycle controls. Disable and Enable (Retry on a failed install) send `PATCH
// /api/tenant-modules/{id}` `{enabled}` after a confirm that names the module (spec p2/41 R19);
// `409 MODULE_ENABLE_BLOCKED` lists its blockers. Check health posts one health check and shows the
// answer. Upgrade lists the module's available versions above the installed one and opens the
// upgrade plan of the chosen one; Uninstall opens the uninstall plan. The block re-reads the install
// after each change and while a lifecycle notice is undelivered (every 2 s, at most 60 s), so
// `pending` turns `active` or `failed` on screen. It mints, shows and holds no secret (spec C18).
import { RouteLink, useBlocks } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { classifyError, fetchAllPages, isApiError } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { useNavigation, usePermissions } from '@kn/shell-api';
import { Badge, Button, buttonVariants, ErrorMessage, PageHeader, Skeleton, useT } from '@kn/ui';
import { useMutation, useQuery, useQueryClient } from '@tanstack/react-query';
import { type ReactNode, useRef, useState } from 'react';
import {
  MODULE_VERSIONS_PATH,
  TENANT_MODULE_HEALTH_CHECKS,
  TENANT_MODULE_HEALTH_CHECKS_PATH,
  TENANT_MODULES,
  TENANT_MODULES_PATH,
} from '../../../api.ts';
import { PrivilegedConfirm } from '../confirm.tsx';
import { routeOf, text } from '../props.ts';
import {
  codeOf,
  compareVersions,
  detailOf,
  type Install,
  isObject,
  metaOf,
  readFindings,
  readInstall,
  readVersion,
  shown,
  str,
} from './model.ts';

/** How often, and for how long, an install with an undelivered notice is read again. */
export const SETTLE_POLL_MS = 2_000;
export const SETTLE_POLL_LIMIT_MS = 60_000;

/** The query of one install, shared by the blocks of its page. */
export const installKey = (slug: string, id: string) =>
  [...recordKeys.all(slug), TENANT_MODULES, 'install', id] as const;

export function useInstall(id: string, poll = false) {
  const client = useApi();
  const since = useRef<number | null>(null);
  return useQuery({
    queryKey: installKey(client.slug, id),
    enabled: id !== '',
    queryFn: async ({ signal }) => {
      const answer = await client.get<{ data?: unknown }>(`${TENANT_MODULES_PATH}/${id}`, { signal });
      const install = readInstall(answer.data.data);
      if (install === null) {
        throw new Error('not an install');
      }
      return install;
    },
    refetchInterval: (query) => {
      if (!poll || query.state.data?.settling !== true) {
        since.current = null;
        return false;
      }
      since.current ??= Date.now();
      return Date.now() - since.current < SETTLE_POLL_LIMIT_MS ? SETTLE_POLL_MS : false;
    },
  });
}

const STATUS_TONE: Readonly<Record<string, 'success' | 'warning' | 'danger' | 'neutral'>> = {
  active: 'success',
  pending: 'warning',
  failed: 'danger',
  disabled: 'neutral',
};

function LastError({ install }: { readonly install: Install }): ReactNode {
  const t = useT();
  const error = install.lastError;
  const failure = isObject(install.health.lastFailure) ? install.health.lastFailure : null;
  if (error === null && failure === null) {
    return null;
  }
  const status = error !== null && isObject(error.meta) ? error.meta.status : undefined;
  return (
    <div data-testid="module-last-error" className="flex flex-col gap-1 text-danger text-sm">
      {error === null ? null : (
        <span>
          {error.code === 'MODULE_NOTICE_REFUSED'
            ? t('setup.modules.header.noticeRefused')
            : error.code === 'MODULE_NOTICE_UNDELIVERED'
              ? t('setup.modules.header.noticeUndelivered')
              : shown(error.code)}
          {typeof status === 'number' ? ` (${String(status)})` : ''} {str(error.detail) ?? ''}
        </span>
      )}
      {failure === null ? null : (
        <span>
          {t('setup.modules.header.lastFailure')} {shown(failure.code)} {shown(failure.at)}
        </span>
      )}
    </div>
  );
}

interface HealthResult {
  readonly ok: boolean;
  readonly text: string;
}

export function ModuleHeader({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const queries = useQueryClient();
  const navigation = useNavigation();
  const permissions = usePermissions();
  const { fallbacks } = useBlocks();
  const id = text(props.install) ?? '';
  const routes = isObject(props.routes) ? props.routes : {};
  const upgradeRoute = routeOf(routes.upgrade);
  const uninstallRoute = routeOf(routes.uninstall);
  const install = useInstall(id, true);
  const [toggling, setToggling] = useState<boolean | null>(null);
  const [upgrading, setUpgrading] = useState(false);
  const [health, setHealth] = useState<HealthResult | null>(null);
  const moduleId = install.data?.moduleId ?? '';
  const installedVersion = install.data?.version ?? '';

  const versions = useQuery({
    queryKey: [...recordKeys.all(client.slug), 'module-upgrades', moduleId, installedVersion],
    enabled: upgrading && moduleId !== '',
    queryFn: async ({ signal }) =>
      (await fetchAllPages<unknown>(client, MODULE_VERSIONS_PATH, { 'filter[moduleId]': moduleId }, { signal }))
        .map(readVersion)
        .filter((version) => version !== null)
        .filter((version) => version.moduleId === moduleId && compareVersions(version.version, installedVersion) > 0)
        .sort((a, b) => compareVersions(b.version, a.version)),
  });

  const check = useMutation({
    mutationFn: async () => {
      const answer = await client.post<{ data?: { attributes?: unknown } }>(TENANT_MODULE_HEALTH_CHECKS_PATH, {
        data: {
          type: TENANT_MODULE_HEALTH_CHECKS,
          relationships: { tenantModule: { data: { type: TENANT_MODULES, id } } },
        },
      });
      return isObject(answer.data.data?.attributes) ? answer.data.data.attributes : {};
    },
    onMutate: () => setHealth(null),
    onSuccess: (a) => {
      setHealth({
        ok: a.healthy === true,
        text: t(a.healthy === true ? 'setup.modules.header.healthy' : 'setup.modules.header.unhealthy', {
          status: a.status === null || a.status === undefined ? '' : shown(a.status),
          code: str(a.code) ?? '',
          durationMs: typeof a.durationMs === 'number' ? a.durationMs : 0,
        }),
      });
      void queries.invalidateQueries({ queryKey: installKey(client.slug, id) });
    },
    onError: (error) => setHealth({ ok: false, text: detailOf(error, t('setup.modules.header.checkFailed')) }),
  });

  if (id === '') {
    return null;
  }
  if (install.isPending) {
    return <Skeleton className="h-8 w-64" />;
  }
  if (install.isError) {
    const kind = classifyError(install.error);
    if (kind === 'not-found') {
      return <fallbacks.NotFound what="record" />;
    }
    if (kind === 'forbidden') {
      return <fallbacks.Forbidden />;
    }
    return (
      <ErrorMessage
        detail={detailOf(install.error, '')}
        requestId={isApiError(install.error) ? install.error.requestId : null}
        onRetry={() => void install.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  const current = install.data;
  const mayManage = permissions.systemPermissions.MANAGE_MODULES === true;
  const degraded = current.health.state === 'degraded';

  return (
    <div data-testid="module-header" className="flex flex-col gap-2">
      <PageHeader
        title={current.name}
        actions={
          mayManage ? (
            <div className="flex flex-wrap gap-2">
              <Button
                variant="secondary"
                testId="module-check-health"
                disabled={check.isPending}
                onClick={() => check.mutate()}
              >
                {t('setup.modules.header.checkHealth')}
              </Button>
              <Button variant="secondary" testId="module-upgrade" onClick={() => setUpgrading((open) => !open)}>
                {t('setup.modules.header.upgrade')}
              </Button>
              {current.enabled ? (
                <Button variant="secondary" testId="module-disable" onClick={() => setToggling(false)}>
                  {t('setup.modules.header.disable')}
                </Button>
              ) : null}
              {!current.enabled || current.status === 'failed' ? (
                <Button variant="secondary" testId="module-enable" onClick={() => setToggling(true)}>
                  {t(current.status === 'failed' ? 'setup.modules.header.retry' : 'setup.modules.header.enable')}
                </Button>
              ) : null}
              {uninstallRoute !== undefined && navigation.has(uninstallRoute) ? (
                <RouteLink
                  route={uninstallRoute}
                  params={{ id }}
                  testId="module-uninstall"
                  className={buttonVariants({ variant: 'danger' })}
                >
                  {t('setup.modules.header.uninstall')}
                </RouteLink>
              ) : null}
            </div>
          ) : undefined
        }
      />
      <dl className="grid max-w-xl grid-cols-[auto_1fr] gap-x-6 gap-y-1 text-sm">
        <dt className="text-muted-fg">{t('setup.modules.header.moduleId')}</dt>
        <dd className="font-mono">{current.moduleId}</dd>
        <dt className="text-muted-fg">{t('setup.modules.header.version')}</dt>
        <dd className="font-mono">{current.version}</dd>
        {current.acknowledgedVersion === null || current.acknowledgedVersion === current.version ? null : (
          <>
            <dt className="text-muted-fg">{t('setup.modules.header.acknowledged')}</dt>
            <dd className="font-mono">{current.acknowledgedVersion}</dd>
          </>
        )}
        <dt className="text-muted-fg">{t('setup.modules.header.status')}</dt>
        <dd className="flex flex-wrap gap-2">
          <Badge tone={STATUS_TONE[current.status] ?? 'neutral'} testId="module-status">
            {current.status}
          </Badge>
          {degraded ? (
            <Badge tone="warning" testId="module-health">
              {shown(current.health.state)}
            </Badge>
          ) : null}
        </dd>
      </dl>
      <LastError install={current} />
      {health === null ? null : (
        <p data-testid="module-health-result" role="status" className={health.ok ? 'text-sm' : 'text-danger text-sm'}>
          {health.text}
        </p>
      )}
      {!upgrading ? null : versions.isPending ? (
        <Skeleton className="h-8 w-64" />
      ) : versions.isError ? (
        <ErrorMessage detail={detailOf(versions.error, '')} />
      ) : versions.data.length === 0 ? (
        <p data-testid="module-upgrade-none" className="text-muted-fg text-sm">
          {t('setup.modules.header.upgradeNone')}
        </p>
      ) : (
        <ul className="flex flex-wrap gap-2">
          {versions.data.map((version) => (
            <li key={version.id}>
              <Button
                size="sm"
                variant="secondary"
                testId={`module-upgrade-${version.id}`}
                onClick={() => {
                  if (upgradeRoute !== undefined && navigation.has(upgradeRoute)) {
                    navigation.navigate(upgradeRoute, { id, version: version.id });
                  }
                }}
              >
                {version.version}
              </Button>
            </li>
          ))}
        </ul>
      )}
      {toggling === null ? null : (
        <PrivilegedConfirm
          open
          onOpenChange={(open) => {
            if (!open) {
              setToggling(null);
            }
          }}
          title={t(toggling ? 'setup.modules.header.enableTitle' : 'setup.modules.header.disableTitle')}
          description={t(
            toggling ? 'setup.modules.header.enableDescription' : 'setup.modules.header.disableDescription',
          )}
          confirmLabel={t(toggling ? 'setup.modules.header.enable' : 'setup.modules.header.disable')}
          tone={toggling ? 'primary' : 'danger'}
          target={`${current.name} (${current.moduleId})`}
          testIds={{ dialog: 'module-toggle-dialog', target: 'module-toggle-target', confirm: 'module-toggle-confirm' }}
          renderError={(error) => {
            const blockers = codeOf(error) === 'MODULE_ENABLE_BLOCKED' ? readFindings(metaOf(error).blockers) : [];
            return (
              <div data-testid="module-toggle-error" role="alert" className="flex flex-col gap-1 text-danger text-sm">
                <span>{detailOf(error, t('setup.modules.header.toggleFailed'))}</span>
                {blockers.map((blocker, index) => (
                  <span key={index}>
                    {blocker.code} {blocker.detail}
                  </span>
                ))}
              </div>
            );
          }}
          onConfirm={async () => {
            await client.patch(`${TENANT_MODULES_PATH}/${id}`, {
              data: { type: TENANT_MODULES, id, attributes: { enabled: toggling } },
            });
            await queries.invalidateQueries({ queryKey: installKey(client.slug, id) });
          }}
          onDone={() => setToggling(null)}
        />
      )}
    </div>
  );
}
