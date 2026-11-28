/**
 * `kn.stat`, the web renderer (kn-dev spec p2/43 R23–R26): a KPI tile, its value, and the delta
 * against a comparison from `delta.ts`. `compare` is a deferred prop: the tile resolves it itself,
 * so a comparison still reading shows its own placeholder and a failed one hides only the delta.
 */
import { Skeleton, useT } from '@kn/ui';
import { type ReactNode, useContext } from 'react';
import { formatValue, MISSING, numericInput, type ValueFormat } from '../format/value.ts';
import { useViewSource } from '../view-runtime/sourcePort.ts';
import { ViewStateContext } from '../view-runtime/statePort.ts';
import { type DeltaMode, type GoodDirection, statDelta, type Trend } from './delta.ts';

export interface StatProps {
  readonly label: string;
  /** A number, a decimal string or null. */
  readonly value: unknown;
  readonly format?: ValueFormat | undefined;
  /** The comparison: a literal or a binding, resolved by the tile (R26). */
  readonly compare?: unknown;
  /** Default `blocks.stat.vsPrevious`. */
  readonly compareLabel?: string | undefined;
  readonly delta?: DeltaMode | undefined;
  readonly goodDirection?: GoodDirection | undefined;
  readonly testId?: string | undefined;
}

/** The arrow for a trend: with the text, a delta is never colour alone (R25). */
const ARROWS: Readonly<Record<Trend, string>> = { up: '▲', down: '▼', flat: '▶' };
const TONE_CLASS = { positive: 'text-success', negative: 'text-danger', neutral: 'text-muted-fg' } as const;

function isBinding(value: unknown): boolean {
  return typeof value === 'object' && value !== null && !Array.isArray(value);
}

type Side = { readonly kind: 'value'; readonly value: unknown } | { readonly kind: 'pending' | 'error' | 'none' };

/** A KPI tile with an optional delta (kn-dev spec p2/43). */
export function Stat({
  label,
  value,
  format,
  compare,
  compareLabel,
  delta = 'percent',
  goodDirection = 'up',
  testId = 'kn-stat',
}: StatProps): ReactNode {
  const t = useT();
  const port = useViewSource();
  const statePort = useContext(ViewStateContext);
  const context = {
    locale: new Intl.DateTimeFormat().resolvedOptions().locale,
    timeZone: statePort?.clock().timeZone ?? 'UTC',
  };
  const readable = value === null || numericInput(value) !== null;
  const valueText = readable ? formatValue(value, format, context) : MISSING;

  let side: Side = { kind: 'none' };
  if (compare !== undefined) {
    if (!isBinding(compare)) {
      side = { kind: 'value', value: compare };
    } else {
      const resolved = port?.resolve(compare) ?? { kind: 'missing' as const };
      side =
        resolved.kind === 'value'
          ? { kind: 'value', value: resolved.value ?? null }
          : resolved.kind === 'pending'
            ? { kind: 'pending' }
            : // A failed or missing comparison hides only the delta (R26).
              { kind: 'error' };
    }
  }
  const change = side.kind === 'value' && readable ? statDelta(value, side.value, delta, goodDirection) : null;
  const against = compareLabel ?? t('blocks.stat.vsPrevious');
  let deltaText: string | null = null;
  if (change !== null) {
    const sign = change.trend === 'up' ? '+' : '';
    const amount =
      change.shown === 'percent' && change.percentText !== null
        ? t('blocks.stat.percent', { value: `${sign}${change.percentText}` })
        : `${sign}${formatValue(change.absolute, format, context)}`;
    deltaText = t('blocks.stat.delta', { delta: amount, against });
  }
  const name = [label, valueText, deltaText].filter((part) => part !== null).join(', ');

  return (
    <section
      data-testid={testId}
      aria-label={name}
      className="flex min-w-40 flex-col gap-1 rounded-md border border-border bg-surface p-3"
    >
      <span className="text-muted-fg text-sm">{label}</span>
      <span data-testid={`${testId}-value`} className="font-semibold text-2xl tabular-nums">
        {valueText}
      </span>
      {readable ? null : (
        <span data-testid={`${testId}-not-a-number`} className="text-muted-fg text-xs">
          {t('blocks.stat.notANumber')}
        </span>
      )}
      {side.kind === 'pending' ? <Skeleton testId={`${testId}-delta-loading`} className="h-4 w-24" /> : null}
      {change === null || deltaText === null ? null : (
        <span
          data-testid={`${testId}-delta`}
          data-trend={change.trend}
          data-tone={change.tone}
          className={`flex items-center gap-1 text-sm ${TONE_CLASS[change.tone]}`}
        >
          <span aria-hidden="true">{ARROWS[change.trend]}</span>
          <span>{deltaText}</span>
        </span>
      )}
    </section>
  );
}
