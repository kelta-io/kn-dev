// `kn-observability.endpoint-table` (kn-dev spec p5/18 C15): the endpoints over the range and
// filters of the page URL, ranked by the route's `sort`. The sort is this component's own state,
// so two tables on one view sort apart. A row opens the request log by route name, with a query
// built as URLSearchParams from values checked again (`requestsQuery`). Every value is text.
import { useApi } from '@kn/sdk/react';
import type { ModuleComponentProps } from '@kn/shell-api';
import { useNavigation } from '@kn/shell-api';
import { useT } from '@kn/ui';
import { useState } from 'react';
import { countText, msText, rateText } from './MetricSummary.tsx';
import {
  type EndpointRow,
  type Endpoints,
  listEndpoints,
  METRIC_KEYS,
  metricFilters,
  oneOf,
  REQUESTS_ROUTE,
  requestsQuery,
  someOf,
} from './metrics.ts';
import { Problem } from './RangeControl.tsx';
import { useRefresh, useUrlState } from './state.ts';
import { useAnswer } from './useList.ts';

export const COLUMNS = [
  'route',
  'method',
  'requests',
  'errors',
  'errorRate',
  'statuses',
  'p50',
  'p95',
  'p99',
  'avg',
] as const;
export type Column = (typeof COLUMNS)[number];

/** The route's sort keys (C8). */
const SORT_KEYS = ['requests', 'errors', 'errorRate', 'p50', 'p95', 'p99', 'avg', 'route'] as const;
type SortKey = (typeof SORT_KEYS)[number];
export const SORTS = [...SORT_KEYS, ...SORT_KEYS.map((key) => `-${key}` as const)] as const;
export type Sort = (typeof SORTS)[number];

const COLUMN_MESSAGE: Readonly<Record<Column, string>> = {
  route: 'route',
  method: 'method',
  requests: 'requests',
  errors: 'errors',
  errorRate: 'error-rate',
  statuses: 'statuses',
  p50: 'p50',
  p95: 'p95',
  p99: 'p99',
  avg: 'avg',
};

const sortKeyOf = (column: Column): SortKey | undefined => oneOf(SORT_KEYS, column);

function cell(row: EndpointRow, column: Column, noRoute: string): string {
  switch (column) {
    case 'route':
      return row.route ?? noRoute;
    case 'method':
      return row.method;
    case 'requests':
      return countText(row.requests);
    case 'errors':
      return countText(row.clientErrors + row.serverErrors);
    case 'errorRate':
      return rateText(row.errorRate);
    case 'statuses':
      return row.statuses.map(([status, n]) => `${status}: ${countText(n)}`).join(', ');
    default:
      return msText(row.latencyMs[column]);
  }
}

export function EndpointTable({ testId, props }: ModuleComponentProps) {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const hasErrors = props.hasErrors === true;
  const limit =
    typeof props.limit === 'number' && Number.isInteger(props.limit) && props.limit >= 1 && props.limit <= 100
      ? props.limit
      : 20;
  const columns = someOf(COLUMNS, props.columns, COLUMNS);
  const [sort, setSort] = useState<Sort>(oneOf(SORTS, props.sort) ?? '-requests');
  const [state] = useUrlState(METRIC_KEYS);
  const refreshed = useRefresh();
  const [range, setRange] = useState<{ from: string | undefined; to: string | undefined }>({
    from: undefined,
    to: undefined,
  });
  const answer = useAnswer<Endpoints>(
    async (query, signal) => {
      const from = query.find(([name]) => name === 'filter[from]')?.[1];
      const to = query.find(([name]) => name === 'filter[to]')?.[1];
      const result = await listEndpoints(api, query, signal);
      // The range a row's link opens: the module's own `meta`, else the range asked for.
      if (!signal.aborted) {
        setRange(
          result.kind === 'ok'
            ? { from: result.value.meta.from ?? from, to: result.value.meta.to ?? to }
            : { from, to },
        );
      }
      return result;
    },
    () => {
      const query = [...metricFilters(state), ['sort', sort] as const, ['page[size]', String(limit)] as const];
      if (hasErrors) {
        query.push(['filter[hasErrors]', 'true']);
      }
      return query;
    },
    JSON.stringify([state, refreshed, sort, limit, hasErrors]),
  );
  const open = (row: EndpointRow) => {
    const query = requestsQuery(row, range, hasErrors);
    if (query === undefined) {
      return;
    }
    // The shell's navigation takes the page query beside the route name (spec p2/28 → URL state,
    // `BlocksNavigation.navigate`); `@kn/shell-api`'s `Navigation` type names only `replace`.
    const options: { readonly replace: boolean; readonly query: Readonly<Record<string, string>> } = {
      replace: false,
      query,
    };
    navigation.navigate(REQUESTS_ROUTE, {}, options);
  };
  const sortBy = (key: SortKey) => {
    const current = sort.startsWith('-') ? sort.slice(1) : sort;
    if (current === key) {
      setSort((sort.startsWith('-') ? key : `-${key}`) as Sort);
    } else {
      setSort(key === 'route' ? key : `-${key}`);
    }
  };
  const noRoute = t('module.kn-observability.endpoints.no-route');
  return (
    <section data-testid={testId}>
      {answer.kind === 'loading' && <p>{t('module.kn-observability.loading')}</p>}
      {(answer.kind === 'unavailable' || answer.kind === 'failed' || answer.kind === 'not-found') && (
        <Problem kind={answer.kind} />
      )}
      {answer.kind === 'ok' && answer.value.rows.length === 0 && (
        <p data-testid="kn-observability-empty">{t('module.kn-observability.empty')}</p>
      )}
      {answer.kind === 'ok' && answer.value.rows.length > 0 && (
        <table>
          <caption>
            {t('module.kn-observability.endpoints.shown', {
              shown: answer.value.rows.length,
              total: answer.value.total,
            })}
          </caption>
          <thead>
            <tr>
              {columns.map((column) => {
                const key = sortKeyOf(column);
                const label = t(`module.kn-observability.column.${COLUMN_MESSAGE[column]}`);
                const ariaSort =
                  key === undefined || (sort !== key && sort !== `-${key}`)
                    ? undefined
                    : sort.startsWith('-')
                      ? 'descending'
                      : 'ascending';
                return (
                  <th key={column} scope="col" {...(ariaSort === undefined ? {} : { 'aria-sort': ariaSort })}>
                    {key === undefined ? (
                      label
                    ) : (
                      <button type="button" onClick={() => sortBy(key)}>
                        {label}
                      </button>
                    )}
                  </th>
                );
              })}
            </tr>
          </thead>
          <tbody>
            {answer.value.rows.map((row) => (
              <tr
                key={row.id}
                data-testid="kn-observability-endpoint-row"
                tabIndex={0}
                onClick={() => open(row)}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') {
                    open(row);
                  }
                }}
              >
                {columns.map((column) => (
                  <td key={column}>{cell(row, column, noRoute)}</td>
                ))}
              </tr>
            ))}
          </tbody>
        </table>
      )}
    </section>
  );
}
