// `kn-observability.metric-summary` (kn-dev spec p5/18 C15): the summary's numbers as tiles, over
// the range and filters of the page URL. Every value is text.
import { useApi } from '@kn/sdk/react';
import type { ModuleComponentProps } from '@kn/shell-api';
import { useT } from '@kn/ui';
import { getSummary, METRIC_KEYS, metricFilters, type Summary, someOf } from './metrics.ts';
import { Problem } from './RangeControl.tsx';
import { useRefresh, useUrlState } from './state.ts';
import { useAnswer } from './useList.ts';

export const TILES = [
  'requests',
  'errorRate',
  'clientErrors',
  'serverErrors',
  'authFailures',
  'rateLimited',
  'avg',
  'p50',
  'p95',
  'p99',
] as const;
export type Tile = (typeof TILES)[number];

/** A count as text. */
export const countText = (value: number): string => value.toLocaleString('en');
/** A latency as text: 3 decimals at most, `—` for no requests (C7). */
export const msText = (value: number | null): string =>
  value === null ? '—' : `${value.toLocaleString('en', { maximumFractionDigits: 1 })} ms`;
/** An error rate (a fraction) as a percentage, `—` for no requests. */
export const rateText = (value: number | null): string =>
  value === null ? '—' : `${(value * 100).toLocaleString('en', { maximumFractionDigits: 2 })} %`;

export function tileText(summary: Summary, tile: Tile): string {
  switch (tile) {
    case 'errorRate':
      return rateText(summary.errorRate);
    case 'avg':
    case 'p50':
    case 'p95':
    case 'p99':
      return msText(summary.latencyMs[tile]);
    default:
      return countText(summary[tile]);
  }
}

export function MetricSummary({ testId, props }: ModuleComponentProps) {
  const t = useT();
  const api = useApi();
  const tiles = someOf(TILES, props.tiles, TILES);
  const [state] = useUrlState(METRIC_KEYS);
  const refreshed = useRefresh();
  const answer = useAnswer<Summary>(
    (query, signal) => getSummary(api, query, signal),
    () => metricFilters(state),
    JSON.stringify([state, refreshed]),
  );
  return (
    <section data-testid={testId}>
      {answer.kind === 'loading' && <p>{t('module.kn-observability.loading')}</p>}
      {(answer.kind === 'unavailable' || answer.kind === 'failed' || answer.kind === 'not-found') && (
        <Problem kind={answer.kind} />
      )}
      {answer.kind === 'ok' && (
        <>
          {answer.value.meta.sampleRatio < 1 && (
            <p data-testid="kn-observability-sampled">
              {t('module.kn-observability.sampled', {
                percent: Math.round(answer.value.meta.sampleRatio * 1000) / 10,
              })}
            </p>
          )}
          {answer.value.requests === 0 && (
            <p data-testid="kn-observability-empty">{t('module.kn-observability.empty')}</p>
          )}
          <dl>
            {tiles.map((tile) => (
              <div key={tile} data-testid="kn-observability-metric-tile" data-metric={tile}>
                <dt>{t(`module.kn-observability.metric.${tile}`)}</dt>
                <dd>{tileText(answer.value, tile)}</dd>
              </div>
            ))}
          </dl>
        </>
      )}
    </section>
  );
}
