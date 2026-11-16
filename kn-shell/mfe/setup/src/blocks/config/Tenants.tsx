// `kn.tenants` (spec p2/19 R13): the platform tenant list (`/api/admin/tenants`), for a platform
// admin. Create a tenant, edit its name and edition, and move its status; a move away from ACTIVE
// is confirmed first. Which moves are allowed is the server's rule: a refused one shows its error.
// Anyone else gets the server's 403 as an error, never another tenant's rows. No delete.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { ApiError } from '@kn/sdk';
import { useApi } from '@kn/sdk/react';
import {
  AlertDialog,
  Badge,
  Button,
  EmptyState,
  ErrorMessage,
  Field,
  Input,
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
import { useQuery, useQueryClient } from '@tanstack/react-query';
import { type FormEvent, type ReactNode, useState } from 'react';
import { disruptive, TENANT_STATUSES } from './model.ts';

interface Tenant {
  readonly id: string;
  readonly attributes: {
    readonly slug: string;
    readonly name: string;
    readonly edition?: string | null;
    readonly status: string;
  };
}

interface TenantPage {
  readonly data: readonly Tenant[];
  readonly links?: { readonly next?: string | null };
}

const detailOf = (error: unknown): string | null =>
  error instanceof ApiError ? (error.errors[0]?.detail ?? error.errors[0]?.code ?? null) : null;

const PAGE_SIZE = 50;

function CreateTenant({ onCreated }: { readonly onCreated: () => void }): ReactNode {
  const t = useT();
  const api = useApi();
  const [draft, setDraft] = useState({ slug: '', name: '', adminEmail: '', edition: '' });
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const submit = async (event: FormEvent) => {
    event.preventDefault();
    setBusy(true);
    setFailure(null);
    try {
      const { edition, ...required } = draft;
      await api.post('/api/admin/tenants', {
        data: { type: 'tenants', attributes: { ...required, ...(edition === '' ? {} : { edition }) } },
      });
      setDraft({ slug: '', name: '', adminEmail: '', edition: '' });
      onCreated();
    } catch (error) {
      setFailure(detailOf(error) ?? t('core.tenants.saveError'));
    } finally {
      setBusy(false);
    }
  };
  const input = (name: keyof typeof draft, label: string, required: boolean) => (
    <Field id={`tenant-new-${name}`} label={label} required={required}>
      {(aria) => (
        <Input
          {...aria}
          required={required}
          value={draft[name]}
          onChange={(event) => setDraft({ ...draft, [name]: event.target.value })}
        />
      )}
    </Field>
  );
  return (
    <Section title={t('core.tenants.create')}>
      <form className="grid gap-2 sm:grid-cols-5" onSubmit={(event) => void submit(event)}>
        {input('slug', t('core.tenants.slug'), true)}
        {input('name', t('core.tenants.name'), true)}
        {input('adminEmail', t('core.tenants.adminEmail'), true)}
        {input('edition', t('core.tenants.edition'), false)}
        <div className="flex items-end">
          <Button type="submit" disabled={busy}>
            {t('core.tenants.createButton')}
          </Button>
        </div>
      </form>
      {failure === null ? null : <ErrorMessage title={failure} testId="error-message" />}
    </Section>
  );
}

function TenantRow({ tenant, onChanged }: { readonly tenant: Tenant; readonly onChanged: () => void }): ReactNode {
  const t = useT();
  const api = useApi();
  const [editing, setEditing] = useState(false);
  const [name, setName] = useState(tenant.attributes.name);
  const [edition, setEdition] = useState(tenant.attributes.edition ?? '');
  const [status, setStatus] = useState(tenant.attributes.status);
  const [confirming, setConfirming] = useState(false);
  const [failure, setFailure] = useState<string | null>(null);
  const [busy, setBusy] = useState(false);
  const patch = async (attributes: Readonly<Record<string, unknown>>) => {
    setBusy(true);
    setFailure(null);
    try {
      await api.patch(`/api/admin/tenants/${encodeURIComponent(tenant.id)}`, {
        data: { type: 'tenants', id: tenant.id, attributes },
      });
      setEditing(false);
      setConfirming(false);
      onChanged();
    } catch (error) {
      setConfirming(false);
      setStatus(tenant.attributes.status);
      setFailure(detailOf(error) ?? t('core.tenants.saveError'));
    } finally {
      setBusy(false);
    }
  };
  const move = () => {
    if (status === tenant.attributes.status) {
      return;
    }
    if (disruptive(status)) {
      setConfirming(true);
    } else {
      void patch({ status });
    }
  };
  return (
    <TableRow data-testid="tenant-row" data-tenant-id={tenant.id} data-status={tenant.attributes.status}>
      <TableCell>{tenant.attributes.slug}</TableCell>
      <TableCell>
        {editing ? (
          <Field id={`tenant-${tenant.id}-name`} label={t('core.tenants.name')}>
            {(aria) => <Input {...aria} value={name} onChange={(event) => setName(event.target.value)} />}
          </Field>
        ) : (
          tenant.attributes.name
        )}
      </TableCell>
      <TableCell>
        {editing ? (
          <Field id={`tenant-${tenant.id}-edition`} label={t('core.tenants.edition')}>
            {(aria) => <Input {...aria} value={edition} onChange={(event) => setEdition(event.target.value)} />}
          </Field>
        ) : (
          (tenant.attributes.edition ?? '')
        )}
      </TableCell>
      <TableCell>
        <Badge tone={tenant.attributes.status === 'ACTIVE' ? 'success' : 'warning'} testId="tenant-status">
          {tenant.attributes.status}
        </Badge>
      </TableCell>
      <TableCell>
        <div className="flex flex-wrap items-end gap-1">
          {editing ? (
            <>
              <Button
                size="sm"
                disabled={busy}
                onClick={() => void patch({ name, edition: edition === '' ? null : edition })}
              >
                {t('core.tenants.save')}
              </Button>
              <Button size="sm" variant="secondary" onClick={() => setEditing(false)}>
                {t('core.tenants.cancel')}
              </Button>
            </>
          ) : (
            <Button size="sm" variant="secondary" onClick={() => setEditing(true)}>
              {t('core.tenants.edit')}
            </Button>
          )}
          <Field id={`tenant-${tenant.id}-status`} label={t('core.tenants.status')}>
            {(aria) => (
              <NativeSelect {...aria} value={status} onChange={(event) => setStatus(event.target.value)}>
                {TENANT_STATUSES.map((option) => (
                  <option key={option} value={option}>
                    {option}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
          <Button size="sm" variant="secondary" disabled={busy || status === tenant.attributes.status} onClick={move}>
            {t('core.tenants.changeStatus')}
          </Button>
        </div>
        {failure === null ? null : <ErrorMessage title={failure} testId="error-message" />}
        <AlertDialog
          open={confirming}
          onOpenChange={(open) => {
            if (!open) {
              setConfirming(false);
              setStatus(tenant.attributes.status);
            }
          }}
          title={t('core.tenants.confirmTitle', { slug: tenant.attributes.slug, status })}
          description={t('core.tenants.confirmBody')}
          confirmLabel={t('core.tenants.changeStatus')}
          cancelLabel={t('core.tenants.cancel')}
          tone="danger"
          busy={busy}
          onConfirm={() => void patch({ status })}
          testId="tenant-status-dialog"
        />
      </TableCell>
    </TableRow>
  );
}

export function Tenants(_: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const client = useQueryClient();
  const [page, setPage] = useState(1);
  const tenants = useQuery({
    queryKey: ['admin-tenants', page],
    queryFn: async ({ signal }) =>
      (
        await api.get<TenantPage>('/api/admin/tenants', {
          signal,
          query: { 'page[number]': String(page), 'page[size]': String(PAGE_SIZE) },
        })
      ).data,
  });
  const refresh = () => void client.invalidateQueries({ queryKey: ['admin-tenants'] });
  return (
    <Page testId="tenants">
      <PageHeader title={t('core.tenants.title')} description={t('core.tenants.description')} />
      {tenants.isPending ? <Skeleton /> : null}
      {tenants.isError ? (
        <ErrorMessage
          title={t('core.tenants.error')}
          detail={detailOf(tenants.error)}
          onRetry={() => void tenants.refetch()}
          testId="error-message"
        />
      ) : null}
      {tenants.isError ? null : <CreateTenant onCreated={refresh} />}
      {tenants.data?.data.length === 0 ? <EmptyState title={t('core.tenants.empty')} testId="empty-state" /> : null}
      {tenants.data === undefined || tenants.data.data.length === 0 ? null : (
        <Table>
          <thead>
            <TableRow>
              <TableHeaderCell>{t('core.tenants.slug')}</TableHeaderCell>
              <TableHeaderCell>{t('core.tenants.name')}</TableHeaderCell>
              <TableHeaderCell>{t('core.tenants.edition')}</TableHeaderCell>
              <TableHeaderCell>{t('core.tenants.status')}</TableHeaderCell>
              <TableHeaderCell>{t('core.tenants.actions')}</TableHeaderCell>
            </TableRow>
          </thead>
          <tbody>
            {tenants.data.data.map((tenant) => (
              <TenantRow key={`${tenant.id}-${tenant.attributes.status}`} tenant={tenant} onChanged={refresh} />
            ))}
          </tbody>
        </Table>
      )}
      <div className="flex gap-2">
        <Button variant="secondary" disabled={page === 1} onClick={() => setPage(page - 1)}>
          {t('core.tenants.previous')}
        </Button>
        <Button
          variant="secondary"
          disabled={(tenants.data?.links?.next ?? null) === null}
          onClick={() => setPage(page + 1)}
        >
          {t('core.tenants.next')}
        </Button>
      </div>
    </Page>
  );
}
