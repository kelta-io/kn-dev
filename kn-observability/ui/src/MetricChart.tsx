// `kn-observability.metric-chart` (kn-dev spec p5/18 C15): one metric's series over the range of
// the page URL, drawn as inline SVG by this bundle's own code (no chart library: a dependency of a
// security path that renders backend data on the app origin). A `null` point is a gap. The step's
// values are also an accessible table. Every value is a text node; the SVG holds only shapes whose
// coordinates are computed numbers, and no `href` of any kind.
import { useApi } from '@kn/sdk/react';
import type { ModuleComponentProps } from '@kn/shell-api';
import { useT } from '@kn/ui';
import {
  listSeries,
  METRIC_KEYS,
  metricFilters,
  oneOf,
  QUANTILES,
  type Quantile,
  SERIES_METRICS,
  type Series,
  type SeriesMetric,
  someOf,
  type Unit,
} from './metrics.ts';
import { Problem } from './RangeControl.tsx';
import { useRefresh, useUrlState } from './state.ts';
import { useAnswer } from './useList.ts';

export const KINDS = ['line', 'area', 'bar'] as const;
export type Kind = (typeof KINDS)[number];

const WIDTH = 600;
const HEIGHT = 200;
const LEFT = 56;
const RIGHT = 8;
const TOP = 8;
const BOTTOM = 20;
/** Series colours: the theme's chart tokens when it has them. */
const COLORS = [
  'var(--kn-chart-1, #2563eb)',
  'var(--kn-chart-2, #d97706)',
  'var(--kn-chart-3, #059669)',
  'var(--kn-chart-4, #9333ea)',
];

/** A value of `unit` as text. */
export function valueText(value: number | null, unit: Unit): string {
  if (value === null) {
    return '—';
  }
  if (unit === 'ms') {
    return `${value.toLocaleString('en', { maximumFractionDigits: 1 })} ms`;
  }
  if (unit === 'requests-per-second') {
    return `${value.toLocaleString('en', { maximumFractionDigits: 3 })} /s`;
  }
  return value.toLocaleString('en', { maximumFractionDigits: 0 });
}

/** The runs of consecutive non-null points: a `null` point ends a run, so it draws as a gap. */
export function runs(points: Series['points']): Array<Array<{ readonly at: number; readonly value: number }>> {
  const out: Array<Array<{ readonly at: number; readonly value: number }>> = [];
  let current: Array<{ readonly at: number; readonly value: number }> = [];
  for (const point of points) {
    if (point.value === null) {
      if (current.length > 0) {
        out.push(current);
      }
      current = [];
    } else {
      current.push({ at: point.at, value: point.value });
    }
  }
  if (current.length > 0) {
    out.push(current);
  }
  return out;
}

const fixed = (n: number): string => (Math.round(n * 100) / 100).toString();

interface Scale {
  readonly x: (at: number) => number;
  readonly y: (value: number) => number;
  readonly max: number;
  readonly start: number;
  readonly end: number;
}

function scale(series: readonly Series[]): Scale | undefined {
  let start = Number.POSITIVE_INFINITY;
  let end = Number.NEGATIVE_INFINITY;
  let max = 0;
  let any = false;
  for (const one of series) {
    for (const point of one.points) {
      start = Math.min(start, point.at);
      end = Math.max(end, point.at);
      if (point.value !== null) {
        any = true;
        max = Math.max(max, point.value);
      }
    }
  }
  if (!any) {
    return undefined;
  }
  const top = max > 0 ? max : 1;
  const span = end > start ? end - start : 1;
  const plotW = WIDTH - LEFT - RIGHT;
  const plotH = HEIGHT - TOP - BOTTOM;
  return {
    x: (at) => LEFT + ((at - start) / span) * plotW,
    y: (value) => TOP + plotH - (Math.max(0, value) / top) * plotH,
    max: top,
    start,
    end,
  };
}

function Shapes({
  series,
  kind,
  at,
  s,
  count,
}: {
  readonly series: Series;
  readonly kind: Kind;
  readonly at: number;
  readonly s: Scale;
  readonly count: number;
}) {
  const color = COLORS[at % COLORS.length];
  const base = s.y(0);
  if (kind === 'bar') {
    const n = Math.max(1, series.points.length);
    const slot = (WIDTH - LEFT - RIGHT) / n;
    const width = Math.max(1, (slot * 0.8) / count);
    return (
      <g fill={color}>
        {series.points.map((point) =>
          point.value === null ? null : (
            <rect
              key={point.at}
              x={fixed(s.x(point.at) - (slot * 0.8) / 2 + at * width)}
              y={fixed(s.y(point.value))}
              width={fixed(width)}
              height={fixed(Math.max(0, base - s.y(point.value)))}
            />
          ),
        )}
      </g>
    );
  }
  return (
    <g>
      {runs(series.points).map((run) => {
        const first = run[0];
        const last = run[run.length - 1];
        if (first === undefined || last === undefined) {
          return null;
        }
        if (run.length === 1) {
          return <circle key={first.at} cx={fixed(s.x(first.at))} cy={fixed(s.y(first.value))} r="2" fill={color} />;
        }
        const line = run.map((p, i) => `${i === 0 ? 'M' : 'L'}${fixed(s.x(p.at))} ${fixed(s.y(p.value))}`).join(' ');
        return (
          <g key={first.at}>
            {kind === 'area' && (
              <path
                d={`${line} L${fixed(s.x(last.at))} ${fixed(base)} L${fixed(s.x(first.at))} ${fixed(base)} Z`}
                fill={color}
                fillOpacity="0.2"
                stroke="none"
              />
            )}
            <path d={line} fill="none" stroke={color} strokeWidth="1.5" />
          </g>
        );
      })}
    </g>
  );
}

const timeText = (at: number): string => new Date(at).toISOString().replace('.000Z', 'Z');

export function MetricChart({ testId, props }: ModuleComponentProps) {
  const t = useT();
  const api = useApi();
  const metric: SeriesMetric = oneOf(SERIES_METRICS, props.metric) ?? 'requests';
  const kind: Kind = oneOf(KINDS, props.kind) ?? 'line';
  const quantiles: readonly Quantile[] = someOf(QUANTILES, props.quantiles, QUANTILES);
  const title =
    typeof props.title === 'string' && props.title !== '' ? props.title : t(`module.kn-observability.chart.${metric}`);
  const [state] = useUrlState(METRIC_KEYS);
  const refreshed = useRefresh();
  const answer = useAnswer<readonly Series[]>(
    (query, signal) => listSeries(api, query, signal),
    () => {
      const query = [...metricFilters(state), ['filter[metric]', metric] as const];
      if (metric === 'latency') {
        query.push(['filter[quantile]', quantiles.join(',')]);
      }
      return query;
    },
    JSON.stringify([state, refreshed, metric, quantiles]),
  );
  const series = answer.kind === 'ok' ? answer.value.filter((one) => one.metric === metric) : [];
  const s = scale(series);
  const name = (one: Series): string => one.quantile ?? title;
  // One table row per step, in time order, with every series' value at it.
  const times = [...new Set(series.flatMap((one) => one.points.map((point) => point.at)))].sort((a, b) => a - b);
  return (
    <section data-testid={testId}>
      <figure data-testid="kn-observability-metric-chart" data-metric={metric}>
        <figcaption>{title}</figcaption>
        {answer.kind === 'loading' && <p>{t('module.kn-observability.loading')}</p>}
        {(answer.kind === 'unavailable' || answer.kind === 'failed' || answer.kind === 'not-found') && (
          <Problem kind={answer.kind} />
        )}
        {answer.kind === 'ok' && s === undefined && (
          <p data-testid="kn-observability-empty">{t('module.kn-observability.empty')}</p>
        )}
        {answer.kind === 'ok' && s !== undefined && (
          <>
            <svg viewBox={`0 0 ${WIDTH} ${HEIGHT}`} width="100%" role="img" aria-label={title} data-kind={kind}>
              <line
                x1={LEFT}
                y1={HEIGHT - BOTTOM}
                x2={WIDTH - RIGHT}
                y2={HEIGHT - BOTTOM}
                stroke="currentColor"
                strokeOpacity="0.4"
              />
              <line x1={LEFT} y1={TOP} x2={LEFT} y2={HEIGHT - BOTTOM} stroke="currentColor" strokeOpacity="0.4" />
              <text x={LEFT - 4} y={TOP + 8} textAnchor="end" fontSize="10" fill="currentColor">
                {valueText(s.max, series[0]?.unit ?? 'count')}
              </text>
              <text x={LEFT - 4} y={HEIGHT - BOTTOM} textAnchor="end" fontSize="10" fill="currentColor">
                0
              </text>
              <text x={LEFT} y={HEIGHT - 4} fontSize="10" fill="currentColor">
                {timeText(s.start)}
              </text>
              <text x={WIDTH - RIGHT} y={HEIGHT - 4} textAnchor="end" fontSize="10" fill="currentColor">
                {timeText(s.end)}
              </text>
              {series.map((one, at) => (
                <Shapes key={name(one)} series={one} kind={kind} at={at} s={s} count={series.length} />
              ))}
            </svg>
            {series.length > 1 && (
              <ul aria-label={t('module.kn-observability.chart.legend')}>
                {series.map((one, at) => (
                  <li key={name(one)} style={{ color: COLORS[at % COLORS.length] }}>
                    {name(one)}
                  </li>
                ))}
              </ul>
            )}
            <details>
              <summary>{t('module.kn-observability.chart.values')}</summary>
              <table>
                <caption>{title}</caption>
                <thead>
                  <tr>
                    <th scope="col">{t('module.kn-observability.column.time')}</th>
                    {series.map((one) => (
                      <th key={name(one)} scope="col">
                        {name(one)}
                      </th>
                    ))}
                  </tr>
                </thead>
                <tbody>
                  {times.map((time) => (
                    <tr key={time}>
                      <th scope="row">{timeText(time)}</th>
                      {series.map((one) => (
                        <td key={name(one)}>
                          {valueText(one.points.find((point) => point.at === time)?.value ?? null, one.unit)}
                        </td>
                      ))}
                    </tr>
                  ))}
                </tbody>
              </table>
            </details>
          </>
        )}
      </figure>
    </section>
  );
}
