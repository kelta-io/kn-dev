/**
 * `kn.progress`, the web renderer (kn-dev spec p2/44 R37–R39): a progressbar or a meter, a bar or
 * a ring, drawn from the core's exact model (`render-models/kn.progress.v1`). A warning or danger
 * tone is also said in text.
 */
import type { RenderModelProgress } from '@kn/protocol';
import { cn } from '@kn/ui';
import type { ReactNode } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Tone = RenderModelProgress['tone'];

const FILL: Readonly<Record<Tone, string>> = {
  neutral: 'bg-primary',
  info: 'bg-primary',
  success: 'bg-success',
  warning: 'bg-warning',
  danger: 'bg-danger',
};
const STROKE: Readonly<Record<Tone, string>> = {
  neutral: 'stroke-primary',
  info: 'stroke-primary',
  success: 'stroke-success',
  warning: 'stroke-warning',
  danger: 'stroke-danger',
};

const UNMEASURED: RenderModelProgress = {
  state: 'indeterminate',
  fraction: null,
  tone: 'neutral',
  valueText: '',
  toneText: null,
  invalidText: null,
  min: 0,
  max: 100,
  value: null,
};

const RING = 40;
const RADIUS = 16;
const CIRCUMFERENCE = 2 * Math.PI * RADIUS;

/** `kn.progress` in a view. */
export function ProgressNode({ props, model = UNMEASURED }: ViewComponentProps<RenderModelProgress>): ReactNode {
  const label = typeof props.label === 'string' ? props.label : '';
  const fraction = model.fraction === null ? 0 : Number(model.fraction);
  const determinate = model.state === 'determinate';
  const shown = props.showValue !== false;
  const aria = {
    role: props.semantics === 'meter' ? 'meter' : 'progressbar',
    'aria-label': label,
    'aria-valuemin': Number(model.min),
    'aria-valuemax': Number(model.max),
    ...(determinate ? { 'aria-valuenow': Number(model.value), 'aria-valuetext': model.valueText } : {}),
  } as const;
  const ring = props.kind === 'ring';
  return (
    <div
      data-testid="kn-progress"
      data-state={model.state}
      data-tone={model.tone}
      className={cn('flex gap-2', ring ? 'items-center' : 'flex-col')}
    >
      <div className="flex items-baseline justify-between gap-2 text-sm">
        <span>{label}</span>
        {shown && !ring ? (
          <span data-testid="kn-progress-value" className="text-muted-fg tabular-nums">
            {model.valueText}
          </span>
        ) : null}
      </div>
      {ring ? (
        <svg {...aria} width={RING} height={RING} viewBox={`0 0 ${RING} ${RING}`} className="-rotate-90 shrink-0">
          <title>{label}</title>
          <circle cx={RING / 2} cy={RING / 2} r={RADIUS} fill="none" strokeWidth={4} className="stroke-muted" />
          {determinate ? (
            <circle
              cx={RING / 2}
              cy={RING / 2}
              r={RADIUS}
              fill="none"
              strokeWidth={4}
              strokeDasharray={`${fraction * CIRCUMFERENCE} ${CIRCUMFERENCE}`}
              className={STROKE[model.tone]}
            />
          ) : null}
        </svg>
      ) : (
        <div {...aria} className="h-2 w-full overflow-hidden rounded-full bg-muted">
          <div
            className={cn('h-full rounded-full', FILL[model.tone], determinate ? '' : 'w-1/3 animate-pulse')}
            style={determinate ? { width: `${fraction * 100}%` } : undefined}
          />
        </div>
      )}
      {shown && ring ? (
        <span data-testid="kn-progress-value" className="text-muted-fg text-sm tabular-nums">
          {model.valueText}
        </span>
      ) : null}
      {model.toneText === null ? null : <span className="text-sm">{model.toneText}</span>}
      {model.invalidText === null ? null : <span className="text-muted-fg text-xs">{model.invalidText}</span>}
    </div>
  );
}
