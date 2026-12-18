import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import {
  Button,
  EmptyState,
  ErrorMessage,
  Page,
  PageHeader,
  Skeleton,
  Table,
  TableCell,
  TableHeaderCell,
  TableRow,
  useT,
} from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';

interface GrantPage {
  readonly data: readonly {
    readonly id: string;
    readonly attributes: {
      readonly tenant: string;
      readonly role: string;
      readonly declarations: readonly string[];
      readonly orgNode: string | null;
      readonly expiresAt: string | null;
      readonly state: string;
    };
  }[];
  readonly links?: { readonly next?: string | null };
}

const PATH = '/api/admin/analytics-grants';
export const GRANT_HEADERS = ['tenant', 'role', 'declarations', 'node', 'expires', 'state'] as const;

/** Mounted by the seeded platform setup view. The endpoint requires a platform session. */
export function AnalyticsGrants(_: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const [page, setPage] = useState(1);
  const grants = useQuery({
    queryKey: [PATH, page],
    queryFn: async ({ signal }) =>
      (await api.get<GrantPage>(PATH, { signal, query: { 'page[number]': String(page), 'page[size]': '50' } })).data,
  });
  const title = t('core.analyticsGrants.title');
  const entries = grants.data?.data ?? [];
  return (
    <Page testId="analytics-grants">
      <PageHeader title={title} />
      {grants.isPending ? <Skeleton /> : null}
      {grants.isError ? (
        <ErrorMessage title={t('core.analyticsGrants.error')} onRetry={() => void grants.refetch()} />
      ) : null}
      {grants.isSuccess && entries.length === 0 ? <EmptyState title={t('core.analyticsGrants.empty')} /> : null}
      {entries.length > 0 ? (
        <Table aria-label={title}>
          <thead>
            <TableRow>
              {GRANT_HEADERS.map((key) => (
                <TableHeaderCell key={key}>{t(`core.analyticsGrants.${key}`)}</TableHeaderCell>
              ))}
            </TableRow>
          </thead>
          <tbody>
            {entries.map(({ id, attributes }) => (
              <TableRow key={id}>
                <TableCell>{attributes.tenant}</TableCell>
                <TableCell>{attributes.role}</TableCell>
                <TableCell>{attributes.declarations.join(', ')}</TableCell>
                <TableCell>{attributes.orgNode ?? t('core.analyticsGrants.allNodes')}</TableCell>
                <TableCell>
                  {attributes.expiresAt === null ? (
                    t('core.analyticsGrants.noExpiry')
                  ) : (
                    <time dateTime={attributes.expiresAt}>{attributes.expiresAt}</time>
                  )}
                </TableCell>
                <TableCell>{attributes.state}</TableCell>
              </TableRow>
            ))}
          </tbody>
        </Table>
      ) : null}
      {page > 1 || grants.data?.links?.next ? (
        <nav aria-label={t('core.analyticsGrants.pagination')} className="flex gap-2">
          <Button variant="secondary" disabled={page === 1} onClick={() => setPage(page - 1)}>
            {t('core.analyticsGrants.previous')}
          </Button>
          <Button variant="secondary" disabled={!grants.data?.links?.next} onClick={() => setPage(page + 1)}>
            {t('core.analyticsGrants.next')}
          </Button>
        </nav>
      ) : null}
    </Page>
  );
}
