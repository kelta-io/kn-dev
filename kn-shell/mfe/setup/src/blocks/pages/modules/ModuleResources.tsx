// `kn.module-resources` (kn-dev spec p4/09 C12, C15): the rows an install's package wrote. For each
// `records/<type>.json` of the installed version's package, one read of that type's config items
// with `filter[provenance]=module:<moduleId>`; each row shows its type, key, `ownership` (`created`
// or `adopted`), and whether the tenant changed or deleted it or a package update waits. A row
// links to the route `routes.item` names, with `{collection, id}`: its config type and its record id
// (`recordId`; a deleted package item has none, and shows no link).
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { fetchAllPages, isApiError } from '@kn/sdk';
import { recordKeys, useApi } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import {
  Badge,
  EmptyState,
  ErrorMessage,
  Skeleton,
  Table,
  TableBody,
  TableCell,
  TableHead,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { configItemsPath } from '../../../api.ts';
import { routeOf, text } from '../props.ts';
import { useInstall } from './ModuleHeader.tsx';
import { detailOf, isObject, packageTypes, readResource, str } from './model.ts';
import { useDeclaredVersion } from './version.ts';

export interface PackageRow {
  readonly type: string;
  readonly key: string;
  readonly recordId: string | null;
  readonly ownership: string | null;
  readonly modified: boolean;
  readonly deleted: boolean;
  readonly packageUpdate: boolean;
}

export function ModuleResources({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const navigation = useNavigation();
  const id = text(props.install) ?? '';
  const routes = isObject(props.routes) ? props.routes : {};
  const itemRoute = routeOf(routes.item);
  const install = useInstall(id);
  const declared = useDeclaredVersion(install.data?.versionId ?? null);
  const moduleId = install.data?.moduleId ?? '';
  const types = declared.data === undefined ? null : packageTypes(declared.data.files);
  const rows = useQuery({
    queryKey: [...recordKeys.all(client.slug), 'module-resources', moduleId, types],
    enabled: types !== null && moduleId !== '',
    queryFn: async ({ signal }): Promise<PackageRow[]> => {
      const read = await Promise.all(
        (types ?? []).map(async (type) => {
          const items = await fetchAllPages<unknown>(
            client,
            configItemsPath(type),
            { 'filter[provenance]': `module:${moduleId}` },
            { signal },
          );
          return items.flatMap((item): PackageRow[] => {
            const a = readResource(item)?.attributes;
            const key = str(a?.key);
            return a === undefined || key === null
              ? []
              : [
                  {
                    type,
                    key,
                    recordId: str(a.recordId),
                    ownership: str(a.ownership),
                    modified: a.modified === true,
                    deleted: a.deleted === true,
                    packageUpdate: a.packageUpdate === true,
                  },
                ];
          });
        }),
      );
      return read.flat();
    },
  });
  if (id === '') {
    return null;
  }
  const failed = [install, declared, rows].find((read) => read.isError);
  if (failed !== undefined) {
    return (
      <ErrorMessage
        detail={detailOf(failed.error, '')}
        requestId={isApiError(failed.error) ? failed.error.requestId : null}
        onRetry={() => void failed.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  }
  if (rows.data === undefined) {
    return <Skeleton className="h-24" />;
  }
  if (rows.data.length === 0) {
    return <EmptyState testId="module-resources-empty" title={t('setup.modules.resources.empty')} />;
  }
  return (
    <Table testId="module-resources">
      <TableHead>
        <TableRow>
          <TableHeaderCell>{t('setup.modules.resources.type')}</TableHeaderCell>
          <TableHeaderCell>{t('setup.modules.resources.key')}</TableHeaderCell>
          <TableHeaderCell>{t('setup.modules.resources.ownership')}</TableHeaderCell>
          <TableHeaderCell>{t('setup.modules.resources.state')}</TableHeaderCell>
        </TableRow>
      </TableHead>
      <TableBody>
        {rows.data.map((row) => {
          const testId = `module-resource-${row.type}-${row.key}`;
          return (
            <TableRow key={`${row.type} ${row.key}`} testId={testId}>
              <TableCell>{row.type}</TableCell>
              <TableCell>
                {itemRoute !== undefined && row.recordId !== null && navigation.has(itemRoute) ? (
                  <RouteLink
                    route={itemRoute}
                    params={{ collection: row.type, id: row.recordId }}
                    className="font-mono underline"
                  >
                    {row.key}
                  </RouteLink>
                ) : (
                  <span className="font-mono">{row.key}</span>
                )}
              </TableCell>
              <TableCell>
                <span data-testid={`${testId}-ownership`}>{row.ownership ?? ''}</span>
              </TableCell>
              <TableCell>
                <span className="flex flex-wrap gap-1">
                  {row.modified ? (
                    <Badge tone="warning" testId={`${testId}-modified`}>
                      {t('setup.modules.resources.modified')}
                    </Badge>
                  ) : null}
                  {row.deleted ? <Badge tone="danger">{t('setup.modules.resources.deleted')}</Badge> : null}
                  {row.packageUpdate ? <Badge>{t('setup.modules.resources.packageUpdate')}</Badge> : null}
                </span>
              </TableCell>
            </TableRow>
          );
        })}
      </TableBody>
    </Table>
  );
}
