// `kn.dependants-list` (spec p2/41, was the component detail's "Used by"): spec p2/08's dependants of
// the config item `configType`/`key`, read from the graph API, one level deep. Without `key`, the
// block reads the item's record `id` in the collection `configType` and takes its `key` attribute
// (the record `kn.record-detail` reads, from the same query cache). A dependant links to the route
// `recordsRoute` names, with its config type as `collection`, when the table has that route.
import { RouteLink } from '@kn/blocks';
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import { isApiError, type JsonApiResource } from '@kn/sdk';
import { useApi, useRecord } from '@kn/sdk/react';
import { useNavigation } from '@kn/shell-api';
import { ErrorMessage, Section, Skeleton, useT } from '@kn/ui';
import { useQuery } from '@tanstack/react-query';
import type { ReactNode } from 'react';
import { text } from '../props.ts';

const str = (value: unknown): string => (typeof value === 'string' ? value : '');

function useDependants(configType: string, key: string | null) {
  const client = useApi();
  return useQuery({
    queryKey: ['kn', client.slug, 'config-items', configType, key, 'dependants'],
    enabled: key !== null,
    queryFn: async ({ signal }) => {
      const response = await client.get<{ data: JsonApiResource[] }>(
        `/api/admin/config/types/${encodeURIComponent(configType)}/items/${encodeURIComponent(key ?? '')}/dependants`,
        { query: [['maxDepth', '1']], signal },
      );
      return response.data.data;
    },
    retry: false,
  });
}

/** The item's key: the `key` prop, else the `key` attribute of its record `id`. */
function useItemKey(configType: string, key: string | null, id: string | null): string | null {
  const record = useRecord(configType, id ?? '', { enabled: key === null && id !== null && configType !== '' });
  if (key !== null) {
    return key;
  }
  const value = record.data?.record.attributes.key;
  return typeof value === 'string' && value !== '' ? value : null;
}

export function DependantsList({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const navigation = useNavigation();
  const configType = text(props.configType) ?? '';
  const key = useItemKey(configType, text(props.key), text(props.id));
  const recordsRoute = text(props.recordsRoute);
  const dependants = useDependants(configType, key);
  let body: ReactNode;
  if (key === null || dependants.isPending) {
    body = <Skeleton className="h-16 w-full" />;
  } else if (dependants.isError) {
    body = (
      <ErrorMessage
        detail={isApiError(dependants.error) ? dependants.error.detail : null}
        requestId={isApiError(dependants.error) ? dependants.error.requestId : null}
        onRetry={() => void dependants.refetch()}
        retryLabel={t('ui.error.retry')}
      />
    );
  } else if (dependants.data.length === 0) {
    body = <p className="text-muted-fg text-sm">{t('core.components.unused')}</p>;
  } else {
    body = (
      <ul className="flex flex-col gap-1 text-sm">
        {dependants.data.map((item, index) => {
          const type = str(item.attributes.configType);
          const itemKey = str(item.attributes.key);
          return (
            <li key={item.id} data-testid={`used-by-${index}`}>
              {recordsRoute !== null && navigation.has(recordsRoute) ? (
                <RouteLink route={recordsRoute} params={{ collection: type }} className="text-primary underline">
                  <span className="text-muted-fg">{type}</span> <span className="font-mono">{itemKey}</span>
                </RouteLink>
              ) : (
                <span className="font-mono">
                  <span className="text-muted-fg">{type}</span> {itemKey}
                </span>
              )}
            </li>
          );
        })}
      </ul>
    );
  }
  return (
    <Section title={t('core.components.usedBy')} testId="component-used-by">
      {body}
    </Section>
  );
}
