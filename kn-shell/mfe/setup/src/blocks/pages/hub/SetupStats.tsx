// `kn.setup-stats` (spec p2/41, was the setup hub's counts; spec p1/11 → Setup hub): one count read
// per `stats` entry, `[{label, collection, filter?}]`, where `label` is a message key. An entry the
// caller may not read is left out, and so is one whose read fails.
import type { ViewComponentProps } from '@kn/blocks/view-runtime';
import type { CollectionQuery, JsonApiListDocument } from '@kn/sdk';
import { recordsQuery, useApi } from '@kn/sdk/react';
import { usePermissions } from '@kn/shell-api';
import { Section, Skeleton, Surface, useT } from '@kn/ui';
import { useQueries } from '@tanstack/react-query';
import { type ReactNode, useMemo } from 'react';

const isObject = (value: unknown): value is Readonly<Record<string, unknown>> =>
  typeof value === 'object' && value !== null && !Array.isArray(value);

/** A scalar as the filter value a list sends (`true` → `'true'`). */
function scalar(value: unknown): string | undefined {
  return typeof value === 'string' || typeof value === 'number' || typeof value === 'boolean'
    ? String(value)
    : undefined;
}

export interface StatSpec {
  /** A message key. */
  readonly label: string;
  readonly collection: string;
  /** Field → value, sent as `filter[<field>][eq]`. */
  readonly filter: Readonly<Record<string, string>>;
}

/** The `stats` prop: `[{label, collection, filter?}]`; a malformed entry is left out. */
export function statSpecs(value: unknown): StatSpec[] {
  if (!Array.isArray(value)) {
    return [];
  }
  return value.flatMap((item): StatSpec[] => {
    if (!isObject(item) || typeof item.label !== 'string' || typeof item.collection !== 'string') {
      return [];
    }
    if (item.collection === '') {
      return [];
    }
    const filter: Record<string, string> = {};
    if (isObject(item.filter)) {
      for (const [key, v] of Object.entries(item.filter)) {
        const s = scalar(v);
        if (s !== undefined) {
          filter[key] = s;
        }
      }
    }
    return [{ label: item.label, collection: item.collection, filter }];
  });
}

export function SetupStats({ props }: ViewComponentProps): ReactNode {
  const t = useT();
  const client = useApi();
  const permissions = usePermissions();
  const stats = useMemo(() => statSpecs(props.stats), [props.stats]);
  const readable = stats.filter((stat) => permissions.objectPermissions[stat.collection]?.canRead !== false);
  const results = useQueries({
    queries: readable.map((stat) => {
      const query: CollectionQuery = {
        page: { number: 1, size: 1 },
        filter: Object.fromEntries(Object.entries(stat.filter).map(([field, value]) => [field, { eq: value }])),
      };
      return recordsQuery(client, stat.collection, query);
    }),
  });
  if (readable.length === 0) {
    return null;
  }
  return (
    <Section title={t('shell.setup.stats')}>
      <div data-testid="setup-stats" className="grid grid-cols-2 gap-2 xl:grid-cols-4">
        {readable.map((stat, index) => {
          const result = results[index];
          if (result?.isError === true) {
            return null;
          }
          const data = result?.data as JsonApiListDocument | undefined;
          return (
            <Surface
              key={`${stat.collection}:${stat.label}`}
              className="flex flex-row items-center justify-between gap-3"
            >
              <span className="font-medium text-muted-fg text-xs tracking-wide">{t(stat.label)}</span>
              {data === undefined ? (
                <span aria-busy="true">
                  <Skeleton className="h-7 w-12" />
                </span>
              ) : (
                <span className="font-semibold text-xl tracking-tight tabular-nums">
                  {t('shell.setup.count', { count: data.meta.page.total })}
                </span>
              )}
            </Surface>
          );
        })}
      </div>
    </Section>
  );
}
