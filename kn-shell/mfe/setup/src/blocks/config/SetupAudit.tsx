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
import { createContext, type FormEvent, type ReactNode, useContext, useId, useState } from 'react';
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

const columnLabels = {
  changedAt: 'changedAt',
  configType: 'type',
  recordId: 'record',
  operation: 'operation',
  actorId: 'actor',
  changedFields: 'fields',
} as const;
const filterLabels = {
  configType: 'type',
  recordId: 'record',
  actorId: 'actor',
  since: 'since',
  until: 'until',
} as const;
type ColumnName = keyof typeof columnLabels;
const CurrentEntry = createContext<Entry | null>(null);
const FilterForm = createContext<{
  draft: AuditFilters;
  types: readonly TypeRow[];
  change: (field: keyof AuditFilters, value: string) => void;
} | null>(null);

function Column({ field, label, testId }: { field: ColumnName; label?: string; testId?: string }) {
  const t = useT();
  const entry = useContext(CurrentEntry);
  if (!entry)
    return <TableHeaderCell testId={testId}>{label || t(`core.audit.${columnLabels[field]}`)}</TableHeaderCell>;
  const row = entry.attributes;
  let value: string;
  switch (field) {
    case 'recordId':
      value = `${row.recordId} · v${row.version}`;
      break;
    case 'actorId':
      value = row.actorId ?? row.source;
      break;
    case 'changedFields':
      value = row.changedFields.join(', ');
      break;
    default:
      value = row[field];
  }
  return <TableCell data-testid={testId}>{value}</TableCell>;
}

export function AuditColumn({ props, testId }: ViewComponentProps) {
  return <Column field={props.field as ColumnName} label={String(props.label ?? '')} testId={testId} />;
}

function Filter({ field, label }: { field: keyof AuditFilters; label?: string }) {
  const t = useT();
  const id = useId();
  const form = useContext(FilterForm);
  if (!form) return null;
  const change = (event: { target: { value: string } }) => form.change(field, event.target.value);
  return (
    <Field id={id} label={label || t(`core.audit.${filterLabels[field]}`)}>
      {(aria) =>
        field === 'configType' ? (
          <NativeSelect {...aria} value={form.draft[field]} onChange={change}>
            <option value="">{t('core.audit.allTypes')}</option>
            {form.types.map((type) => (
              <option key={type.id} value={type.attributes.name}>
                {type.attributes.displayName ?? type.attributes.name}
              </option>
            ))}
          </NativeSelect>
        ) : (
          <Input
            {...aria}
            value={form.draft[field]}
            onChange={change}
            {...(field === 'since' || field === 'until' ? { placeholder: t(`core.audit.${field}Example`) } : {})}
          />
        )
      }
    </Field>
  );
}

export function AuditFilter({ props }: ViewComponentProps) {
  return <Filter field={props.field as keyof AuditFilters} label={String(props.label ?? '')} />;
}

export function SetupAudit({ props, slots }: ViewComponentProps): ReactNode {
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
  const columns =
    slots.columns ?? (Object.keys(columnLabels) as ColumnName[]).map((field) => <Column key={field} field={field} />);
  const controls =
    slots.filters ??
    (Object.keys(filterLabels) as (keyof AuditFilters)[]).map((field) => <Filter key={field} field={field} />);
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
        <FilterForm.Provider
          value={{
            draft,
            types: types.data ?? [],
            change: (field, value) => setDraft((previous) => ({ ...previous, [field]: value })),
          }}
        >
          {controls}
        </FilterForm.Provider>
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
            <TableRow>{columns}</TableRow>
          </thead>
          <tbody>
            {page.data.data.map((entry) => (
              <TableRow key={entry.id} data-testid="config-audit-entry" data-entry-id={entry.id}>
                <CurrentEntry.Provider value={entry}>{columns}</CurrentEntry.Provider>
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
