// `kn-observability.metric-range` (kn-dev spec p5/18 C15): the dashboards' range presets, a custom
// range, a route and a method filter and a Refresh button, kept in the page URL (`range`, `from`,
// `to`, `route`, `method`) so every dashboard component on the view reads the same values.
import { useApi } from '@kn/sdk/react';
import type { ModuleComponentProps } from '@kn/shell-api';
import { useT } from '@kn/ui';
import { useEffect, useId, useState } from 'react';
import type { Answer } from './api.ts';
import { type Endpoints, listEndpoints, METHODS, METRIC_KEYS, metricFilters, oneOf, someOf } from './metrics.ts';
import { METRIC_DEFAULT_RANGE, METRIC_PRESETS, refreshAll, useRefresh, useUrlState } from './state.ts';

/** The `meta.maxHours` of a `RANGE_TOO_LONG` answer, else undefined. */
export function rangeTooLong<T>(answer: Answer<T> | { readonly kind: 'loading' }): number | undefined {
  return answer.kind === 'failed' && answer.code === 'RANGE_TOO_LONG' ? answer.maxHours : undefined;
}

export function MetricRange({ testId, props }: ModuleComponentProps) {
  const t = useT();
  const api = useApi();
  const id = useId();
  const ranges = someOf(METRIC_PRESETS, props.ranges, METRIC_PRESETS);
  const defaultRange = oneOf(METRIC_PRESETS, props.defaultRange) ?? METRIC_DEFAULT_RANGE;
  const [state, update] = useUrlState(METRIC_KEYS);
  const refreshed = useRefresh();
  const [routes, setRoutes] = useState<Answer<Endpoints> | { readonly kind: 'loading' }>({ kind: 'loading' });
  // The other components read an empty `range` as the dashboards' default; a view that sets
  // another default writes it once.
  useEffect(() => {
    if (state.range === '' && defaultRange !== METRIC_DEFAULT_RANGE) {
      update({ range: defaultRange });
    }
  }, [state.range, defaultRange, update]);
  const selected = state.range === '' ? defaultRange : state.range;
  // The route select's options: the range's endpoints, without the route and method filters.
  const rangeKey = JSON.stringify([selected, state.from, state.to, refreshed]);
  // biome-ignore lint/correctness/useExhaustiveDependencies: refetch exactly when the range changes
  useEffect(() => {
    const controller = new AbortController();
    const query = [
      ...metricFilters({ range: selected, from: state.from, to: state.to, route: '', method: '' }),
      ['sort', 'route'] as const,
      ['page[size]', '100'] as const,
    ];
    listEndpoints(api, query, controller.signal).then(
      (answer) => {
        if (!controller.signal.aborted) {
          setRoutes(answer);
        }
      },
      () => {
        if (!controller.signal.aborted) {
          setRoutes({ kind: 'unavailable' });
        }
      },
    );
    return () => controller.abort();
  }, [rangeKey]);
  const names = new Set<string>();
  if (routes.kind === 'ok') {
    for (const row of routes.value.rows) {
      if (row.route !== null) {
        names.add(row.route);
      }
    }
  }
  if (state.route !== '') {
    names.add(state.route);
  }
  const maxHours = rangeTooLong(routes);
  return (
    <fieldset data-testid={testId}>
      <fieldset>
        <legend>{t('module.kn-observability.range.label')}</legend>
        {ranges.map((key) => (
          <button key={key} type="button" aria-pressed={selected === key} onClick={() => update({ range: key })}>
            {key}
          </button>
        ))}
        <button type="button" aria-pressed={selected === 'custom'} onClick={() => update({ range: 'custom' })}>
          {t('module.kn-observability.range.custom')}
        </button>
      </fieldset>
      {selected === 'custom' && (
        <>
          <label htmlFor={`${id}-from`}>{t('module.kn-observability.range.from')}</label>
          <input
            id={`${id}-from`}
            type="datetime-local"
            value={state.from}
            onChange={(event) => update({ from: event.target.value })}
          />
          <label htmlFor={`${id}-to`}>{t('module.kn-observability.range.to')}</label>
          <input
            id={`${id}-to`}
            type="datetime-local"
            value={state.to}
            onChange={(event) => update({ to: event.target.value })}
          />
        </>
      )}
      <label>
        {t('module.kn-observability.filter.route')}
        <select value={state.route} onChange={(event) => update({ route: event.target.value })}>
          <option value="">{t('module.kn-observability.filter.any')}</option>
          {[...names].sort().map((name) => (
            <option key={name} value={name}>
              {name}
            </option>
          ))}
        </select>
      </label>
      <label>
        {t('module.kn-observability.filter.method')}
        <select value={state.method} onChange={(event) => update({ method: event.target.value })}>
          <option value="">{t('module.kn-observability.filter.any')}</option>
          {METHODS.map((verb) => (
            <option key={verb} value={verb}>
              {verb}
            </option>
          ))}
        </select>
      </label>
      <button type="button" onClick={refreshAll}>
        {t('module.kn-observability.refresh')}
      </button>
      {maxHours !== undefined && (
        <p role="alert" data-testid="kn-observability-range-too-long">
          {t('module.kn-observability.range.too-long', { hours: maxHours })}
        </p>
      )}
    </fieldset>
  );
}
