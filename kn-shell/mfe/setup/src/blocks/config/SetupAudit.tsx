// `kn.config-audit` (spec p2/19 R7, C1): the setup audit trail, a read projection of metadata
// history across the config types the caller may read (`GET /api/admin/config/audit`). Newest
// first, filtered by type, item, actor and a bounded range. Pages follow the server's `next` link
// (an opaque `filter[before]` position), never an offset; a commit after the first page may need
// Refresh, which starts again from the newest entry.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import {
  Button,
  EmptyState,
  ErrorMessage,
  Field,
  Input,
  NativeSelect,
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
import { type FormEvent, type ReactNode, useState } from 'react';
import { type AuditFilters, auditQuery, NO_AUDIT_FILTERS, nextPosition, nextRange } from './model.ts';

interface Entry {
  readonly id: string;
  readonly attributes: {
    readonly configType: string;
    readonly recordId: string;
    readonly version: string;
    readonly operation: string;
    readonly source: string;
    readonly changedAt: string;
    readonly actorId: string | null;
    readonly changedFields: readonly string[];
  };
}

interface AuditPage {
  readonly data: readonly Entry[];
  readonly links?: { readonly next?: string | null };
}

interface TypeRow {
  readonly id: string;
  readonly attributes: { readonly name: string; readonly displayName?: string | null };
}

const PAGE_SIZES = [1, 10, 25, 50, 100] as const;

export function SetupAudit({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const initialSize = typeof props.pageSize === 'number' ? props.pageSize : 25;
  const [draft, setDraft] = useState<AuditFilters>(NO_AUDIT_FILTERS);
  const [filters, setFilters] = useState<AuditFilters>(NO_AUDIT_FILTERS);
  const [size, setSize] = useState(initialSize);
  const [before, setBefore] = useState<string | null>(null);
  const [round, setRound] = useState(0);
  const types = useQuery({
    queryKey: ['config-types'],
    queryFn: async ({ signal }) =>
      (await api.get<{ readonly data: readonly TypeRow[] }>('/api/admin/config/types', { signal })).data.data,
  });
  const page = useQuery({
    queryKey: ['config-audit', filters, size, before, round],
    queryFn: async ({ signal }) =>
      (await api.get<AuditPage>('/api/admin/config/audit', { signal, query: auditQuery(filters, size, before) })).data,
  });
  const next = page.data?.links?.next ?? null;
  const position = nextPosition(next);
  const apply = (event: FormEvent) => {
    event.preventDefault();
    setFilters(draft);
    setBefore(null);
  };
  const set = (name: keyof AuditFilters) => (event: { target: { value: string } }) =>
    setDraft({ ...draft, [name]: event.target.value });
  return (
    <Page testId="config-audit">
      <PageHeader
        title={t('core.audit.title')}
        description={t('core.audit.description')}
        actions={
          <Button
            variant="secondary"
            onClick={() => {
              setBefore(null);
              setRound(round + 1);
            }}
          >
            {t('core.audit.refresh')}
          </Button>
        }
      />
      <form className="grid gap-2 sm:grid-cols-3 lg:grid-cols-6" onSubmit={apply} aria-label={t('core.audit.filters')}>
        <Field id="audit-type" label={t('core.audit.type')}>
          {(aria) => (
            <NativeSelect {...aria} value={draft.configType} onChange={set('configType')}>
              <option value="">{t('core.audit.allTypes')}</option>
              {types.data?.map((type) => (
                <option key={type.id} value={type.attributes.name}>
                  {type.attributes.displayName ?? type.attributes.name}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field id="audit-record" label={t('core.audit.record')}>
          {(aria) => <Input {...aria} value={draft.recordId} onChange={set('recordId')} />}
        </Field>
        <Field id="audit-actor" label={t('core.audit.actor')}>
          {(aria) => <Input {...aria} value={draft.actorId} onChange={set('actorId')} />}
        </Field>
        <Field id="audit-since" label={t('core.audit.since')}>
          {(aria) => (
            <Input {...aria} placeholder={t('core.audit.sinceExample')} value={draft.since} onChange={set('since')} />
          )}
        </Field>
        <Field id="audit-until" label={t('core.audit.until')}>
          {(aria) => (
            <Input {...aria} placeholder={t('core.audit.untilExample')} value={draft.until} onChange={set('until')} />
          )}
        </Field>
        <div className="flex items-end">
          <Button type="submit">{t('core.audit.apply')}</Button>
        </div>
      </form>
      {page.isPending ? <Skeleton /> : null}
      {page.isError ? (
        <ErrorMessage title={t('core.audit.error')} onRetry={() => void page.refetch()} testId="error-message" />
      ) : null}
      {page.data !== undefined && page.data.data.length === 0 ? (
        <EmptyState title={t('core.audit.empty')} testId="empty-state" />
      ) : null}
      {page.data !== undefined && page.data.data.length > 0 ? (
        <Table>
          <thead>
            <TableRow>
              <TableHeaderCell>{t('core.audit.changedAt')}</TableHeaderCell>
              <TableHeaderCell>{t('core.audit.type')}</TableHeaderCell>
              <TableHeaderCell>{t('core.audit.record')}</TableHeaderCell>
              <TableHeaderCell>{t('core.audit.operation')}</TableHeaderCell>
              <TableHeaderCell>{t('core.audit.actor')}</TableHeaderCell>
              <TableHeaderCell>{t('core.audit.fields')}</TableHeaderCell>
            </TableRow>
          </thead>
          <tbody>
            {page.data.data.map((entry) => (
              <TableRow key={entry.id} data-testid="config-audit-entry" data-entry-id={entry.id}>
                <TableCell>{entry.attributes.changedAt}</TableCell>
                <TableCell>{entry.attributes.configType}</TableCell>
                <TableCell>
                  {entry.attributes.recordId} · v{entry.attributes.version}
                </TableCell>
                <TableCell>{entry.attributes.operation}</TableCell>
                <TableCell>{entry.attributes.actorId ?? entry.attributes.source}</TableCell>
                <TableCell>{entry.attributes.changedFields.join(', ')}</TableCell>
              </TableRow>
            ))}
          </tbody>
        </Table>
      ) : null}
      <div className="flex items-end gap-2">
        <Field id="audit-size" label={t('core.audit.pageSize')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              value={String(size)}
              onChange={(event) => {
                setSize(Number(event.target.value));
                setBefore(null);
              }}
            >
              {PAGE_SIZES.map((option) => (
                <option key={option} value={option}>
                  {option}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        {before === null ? null : (
          <Button variant="secondary" onClick={() => setBefore(null)}>
            {t('core.audit.first')}
          </Button>
        )}
        <Button
          variant="secondary"
          disabled={position === null}
          onClick={() => {
            const range = nextRange(next);
            if (range !== null) {
              setFilters({ ...filters, ...range });
            }
            setBefore(position);
          }}
        >
          {t('core.audit.next')}
        </Button>
      </div>
    </Page>
  );
}
