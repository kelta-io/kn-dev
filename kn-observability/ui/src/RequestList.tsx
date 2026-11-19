// `kn-observability.request-list` (kn-dev spec p5/17 C26; 1.1.0, spec p5/18 C16: the `route` URL
// key, sent as `filter[route]`, so an endpoint row opens its requests): the tenant's requests,
// newest first.
// Every value is text; the only link is a row's request, by route name, from a validated id.
import { useApi } from '@kn/sdk/react';
import type { ModuleComponentProps } from '@kn/shell-api';
import { useNavigation } from '@kn/shell-api';
import { useT } from '@kn/ui';
import { useState } from 'react';
import { listRequests, type RequestRow } from './api.ts';
import { METHODS } from './metrics.ts';
import { Problem, RangeControl } from './RangeControl.tsx';
import { rangeQuery, useUrlState } from './state.ts';
import { useList } from './useList.ts';

const KEYS = ['range', 'from', 'to', 'route', 'method', 'status', 'path', 'user', 'requestId'] as const;
const STATUSES = ['1xx', '2xx', '3xx', '4xx', '5xx'] as const;
export const REQUEST_ROUTE = 'kn-observability.request';

/** The filters of the URL state as the route's `filter[…]` parameters. */
export function requestFilters(
  state: Readonly<Record<(typeof KEYS)[number], string>>,
): Array<readonly [string, string]> {
  const out = rangeQuery(state.range, state.from, state.to);
  for (const key of ['route', 'method', 'status', 'path', 'user', 'requestId'] as const) {
    if (state[key] !== '') {
      out.push([`filter[${key}]`, state[key]]);
    }
  }
  return out;
}

export function RequestList({ testId }: ModuleComponentProps) {
  const t = useT();
  const api = useApi();
  const navigation = useNavigation();
  const [state, update] = useUrlState(KEYS);
  const [cursor, setCursor] = useState<ReadonlyArray<readonly [string, string]> | undefined>(undefined);
  const [refreshed, setRefreshed] = useState(0);
  const key = JSON.stringify([state, cursor, refreshed]);
  const list = useList<RequestRow>(
    (query, signal) => listRequests(api, query, signal),
    () => cursor ?? requestFilters(state),
    key,
  );
  const change = (changes: Partial<Record<(typeof KEYS)[number], string>>) => {
    setCursor(undefined);
    update(changes);
  };
  return (
    <section data-testid={testId}>
      <RangeControl range={state.range} from={state.from} to={state.to} onChange={change} />
      <fieldset>
        <label>
          {t('module.kn-observability.filter.route')}
          <input
            value={state.route}
            maxLength={200}
            onChange={(event) => change({ route: event.target.value.trim() })}
          />
        </label>
        <label>
          {t('module.kn-observability.filter.method')}
          <select value={state.method} onChange={(event) => change({ method: event.target.value })}>
            <option value="">{t('module.kn-observability.filter.any')}</option>
            {METHODS.map((method) => (
              <option key={method} value={method}>
                {method}
              </option>
            ))}
          </select>
        </label>
        <label>
          {t('module.kn-observability.filter.status')}
          <select value={state.status} onChange={(event) => change({ status: event.target.value })}>
            <option value="">{t('module.kn-observability.filter.any')}</option>
            {STATUSES.map((status) => (
              <option key={status} value={status}>
                {status}
              </option>
            ))}
          </select>
        </label>
        <label>
          {t('module.kn-observability.filter.path')}
          <input value={state.path} maxLength={200} onChange={(event) => change({ path: event.target.value })} />
        </label>
        <label>
          {t('module.kn-observability.filter.user')}
          <input value={state.user} onChange={(event) => change({ user: event.target.value.trim() })} />
        </label>
        <label>
          {t('module.kn-observability.filter.request-id')}
          <input
            value={state.requestId}
            maxLength={64}
            onChange={(event) => change({ requestId: event.target.value.trim() })}
          />
        </label>
      </fieldset>
      <button
        type="button"
        onClick={() => {
          setCursor(undefined);
          setRefreshed((n) => n + 1);
        }}
      >
        {t('module.kn-observability.refresh')}
      </button>
      {list.kind === 'loading' && <p>{t('module.kn-observability.loading')}</p>}
      {(list.kind === 'unavailable' || list.kind === 'failed' || list.kind === 'not-found') && (
        <Problem kind={list.kind} />
      )}
      {list.kind === 'ok' && list.value.sampleRatio < 1 && (
        <p data-testid="kn-observability-sampled">
          {t('module.kn-observability.sampled', { percent: Math.round(list.value.sampleRatio * 1000) / 10 })}
        </p>
      )}
      {list.kind === 'ok' && list.value.rows.length === 0 && (
        <p data-testid="kn-observability-empty">{t('module.kn-observability.empty')}</p>
      )}
      {list.kind === 'ok' && list.value.rows.length > 0 && (
        <table>
          <thead>
            <tr>
              <th>{t('module.kn-observability.column.time')}</th>
              <th>{t('module.kn-observability.column.method')}</th>
              <th>{t('module.kn-observability.column.path')}</th>
              <th>{t('module.kn-observability.column.status')}</th>
              <th>{t('module.kn-observability.column.duration')}</th>
              <th>{t('module.kn-observability.column.trace')}</th>
            </tr>
          </thead>
          <tbody>
            {list.value.rows.map((row) => (
              <tr
                key={row.id}
                data-testid="kn-observability-request-row"
                tabIndex={0}
                onClick={() => navigation.navigate(REQUEST_ROUTE, { traceId: row.traceId })}
                onKeyDown={(event) => {
                  if (event.key === 'Enter') {
                    navigation.navigate(REQUEST_ROUTE, { traceId: row.traceId });
                  }
                }}
              >
                <td>{row.startedAt}</td>
                <td>{row.method}</td>
                <td>{row.path}</td>
                <td>{row.status === null ? '' : String(row.status)}</td>
                <td>{`${row.durationMs.toFixed(1)} ms`}</td>
                <td>
                  <a href={navigation.href(REQUEST_ROUTE, { traceId: row.traceId })}>{row.traceId.slice(0, 16)}</a>
                </td>
              </tr>
            ))}
          </tbody>
        </table>
      )}
      {list.kind === 'ok' && list.value.next !== undefined && (
        <button type="button" onClick={() => setCursor(list.value.next)}>
          {t('module.kn-observability.next')}
        </button>
      )}
    </section>
  );
}
