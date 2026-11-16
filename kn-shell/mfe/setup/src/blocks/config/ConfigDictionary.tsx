// `kn.config-dictionary` (spec p2/19 R11): the config registry as a data dictionary. Pick a type,
// then an item, and see what it depends on and what depends on it, direct and transitive, from
// the config graph (`/api/admin/config/types/{type}/items/{key}/dependencies|dependants`). Items
// are named by natural key; a missing reference is shown, and deletion impact stays the server's.
// Each type links to its generated editor (R12) through the view's `editorRoute`.
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { useApi } from '@kn/sdk/react';
import {
  Badge,
  EmptyState,
  ErrorMessage,
  Field,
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
import { useQuery } from '@tanstack/react-query';
import { type ReactNode, useState } from 'react';

interface TypeRow {
  readonly id: string;
  readonly attributes: {
    readonly name: string;
    readonly displayName?: string | null;
    readonly description?: string | null;
    readonly readOnly?: boolean;
    readonly naturalKey?: readonly string[];
  };
}

interface Item {
  readonly id: string;
  readonly attributes: {
    readonly configType: string;
    readonly key: string;
    readonly provenance?: string;
    readonly modified?: boolean;
  };
  readonly meta?: {
    readonly distance?: number;
    readonly edges?: readonly { readonly path: string; readonly missing?: boolean; readonly required?: boolean }[];
  };
}

function Impact({
  type,
  itemKey,
  leaf,
}: {
  readonly type: string;
  readonly itemKey: string;
  readonly leaf: 'dependencies' | 'dependants';
}): ReactNode {
  const t = useT();
  const api = useApi();
  const reached = useQuery({
    queryKey: ['config-impact', type, itemKey, leaf],
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: readonly Item[] }>(
          `/api/admin/config/types/${encodeURIComponent(type)}/items/${encodeURIComponent(itemKey)}/${leaf}`,
          { signal },
        )
      ).data.data,
  });
  return (
    <Section title={t(leaf === 'dependencies' ? 'core.dictionary.dependencies' : 'core.dictionary.dependants')}>
      <div data-testid={leaf === 'dependencies' ? 'config-dependencies' : 'config-dependants'}>
        {reached.isPending ? <Skeleton /> : null}
        {reached.isError ? (
          <ErrorMessage
            title={t('core.dictionary.error')}
            onRetry={() => void reached.refetch()}
            testId="error-message"
          />
        ) : null}
        {reached.data?.length === 0 ? <EmptyState title={t('core.dictionary.none')} testId="empty-state" /> : null}
        {reached.data !== undefined && reached.data.length > 0 ? (
          <ul className="grid gap-1 text-sm">
            {reached.data.map((item) => (
              <li key={item.id} data-testid="config-impact-item" data-item-id={item.id}>
                {item.attributes.configType}/{item.attributes.key}{' '}
                <Badge>{t('core.dictionary.distance', { distance: item.meta?.distance ?? 0 })}</Badge>
                {item.meta?.edges?.map((edge) => (
                  <span key={edge.path} className="ml-2 text-xs">
                    {edge.path}
                    {edge.missing === true ? (
                      <Badge tone="danger" className="ml-1">
                        {t('core.dictionary.missing')}
                      </Badge>
                    ) : null}
                  </span>
                ))}
              </li>
            ))}
          </ul>
        ) : null}
      </div>
    </Section>
  );
}

export function ConfigDictionary({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const api = useApi();
  const editorRoute = typeof props.editorRoute === 'string' && props.editorRoute !== '' ? props.editorRoute : null;
  const [type, setType] = useState('');
  const [itemKey, setItemKey] = useState('');
  const types = useQuery({
    queryKey: ['config-types'],
    queryFn: async ({ signal }) =>
      (await api.get<{ readonly data: readonly TypeRow[] }>('/api/admin/config/types', { signal })).data.data,
  });
  const items = useQuery({
    queryKey: ['config-items', type],
    enabled: type !== '',
    queryFn: async ({ signal }) =>
      (
        await api.get<{ readonly data: readonly Item[] }>(`/api/admin/config/types/${encodeURIComponent(type)}/items`, {
          signal,
          query: { 'page[size]': '200' },
        })
      ).data.data,
  });
  const chosen = types.data?.find((row) => row.attributes.name === type);
  return (
    <Page testId="config-dictionary">
      <PageHeader title={t('core.dictionary.title')} description={t('core.dictionary.description')} />
      {types.isPending ? <Skeleton /> : null}
      {types.isError ? (
        <ErrorMessage title={t('core.dictionary.error')} onRetry={() => void types.refetch()} testId="error-message" />
      ) : null}
      {types.data === undefined ? null : (
        <Table>
          <thead>
            <TableRow>
              <TableHeaderCell>{t('core.dictionary.type')}</TableHeaderCell>
              <TableHeaderCell>{t('core.dictionary.naturalKey')}</TableHeaderCell>
              <TableHeaderCell>{t('core.dictionary.access')}</TableHeaderCell>
            </TableRow>
          </thead>
          <tbody>
            {types.data.map((row) => (
              <TableRow key={row.id} data-testid="config-type-row" data-type={row.attributes.name}>
                <TableCell>
                  {editorRoute === null ? (
                    (row.attributes.displayName ?? row.attributes.name)
                  ) : (
                    <RouteLink route={editorRoute} params={{ collection: row.attributes.name }}>
                      {row.attributes.displayName ?? row.attributes.name}
                    </RouteLink>
                  )}
                  <span className="ml-2 text-xs text-muted-fg">{row.attributes.name}</span>
                </TableCell>
                <TableCell>{row.attributes.naturalKey?.join(', ') ?? ''}</TableCell>
                <TableCell>
                  {row.attributes.readOnly === true ? <Badge>{t('core.dictionary.readOnly')}</Badge> : null}
                </TableCell>
              </TableRow>
            ))}
          </tbody>
        </Table>
      )}
      <div className="grid gap-2 sm:grid-cols-2">
        <Field id="dictionary-type" label={t('core.dictionary.type')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              value={type}
              onChange={(event) => {
                setType(event.target.value);
                setItemKey('');
              }}
            >
              <option value="">{t('core.dictionary.pickType')}</option>
              {types.data?.map((row) => (
                <option key={row.id} value={row.attributes.name}>
                  {row.attributes.displayName ?? row.attributes.name}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
        <Field id="dictionary-item" label={t('core.dictionary.item')} description={chosen?.attributes.description}>
          {(aria) => (
            <NativeSelect
              {...aria}
              value={itemKey}
              disabled={items.data === undefined}
              onChange={(event) => setItemKey(event.target.value)}
            >
              <option value="">{t('core.dictionary.pickItem')}</option>
              {items.data?.map((item) => (
                <option key={item.id} value={item.attributes.key}>
                  {item.attributes.key}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      </div>
      {items.isError ? (
        <ErrorMessage title={t('core.dictionary.error')} onRetry={() => void items.refetch()} testId="error-message" />
      ) : null}
      {type === '' || itemKey === '' ? null : (
        <div className="grid gap-4 lg:grid-cols-2">
          <Impact type={type} itemKey={itemKey} leaf="dependencies" />
          <Impact type={type} itemKey={itemKey} leaf="dependants" />
        </div>
      )}
    </Page>
  );
}
