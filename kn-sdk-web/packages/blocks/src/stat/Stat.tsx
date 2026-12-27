/**
 * `kn.stat`, the web renderer (kn-dev spec p2/43 R23–R26, p2/46 R25): a KPI tile drawn from the
 * core's model, its value text and the exact delta against a comparison. The core resolves
 * `compare` itself, so a comparison still reading shows its own placeholder and a failed one hides
 * only the delta; `caption` is one line under them, and with a route the label is the one link
 * (kn-dev spec p8/36 R34–R36). The words around the numbers are this renderer's messages.
 */
import type { RenderModelStat } from '@kn/protocol';
import { cn, Skeleton, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { useBlocks } from '../context.tsx';
import { plainClick } from '../plain-click.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Trend = NonNullable<RenderModelStat['delta']>['trend'];

/** The arrow for a trend: with the text, a delta is never colour alone (R25). */
const ARROWS: Readonly<Record<Trend, string>> = { up: '▲', down: '▼', flat: '▶' };
const TONE_CLASS = { positive: 'text-success', negative: 'text-danger', neutral: 'text-muted-fg' } as const;

const DEFAULT_MODEL: RenderModelStat = {
  value: { raw: null, text: '—', readable: true },
  compare: 'none',
  delta: null,
};

function LabelLink({
  testId,
  link,
  open,
  children,
}: {
  readonly testId: string;
  readonly link: NonNullable<RenderModelStat['link']>;
  readonly open: () => void;
  readonly children: ReactNode;
}): ReactNode {
  const { navigation } = useBlocks();
  return (
    <a
      data-testid={testId}
      href={navigation.href(link.route, link.params)}
      className="self-start text-primary text-sm underline-offset-2 hover:underline"
      onClick={(event) => {
        if (!plainClick(event)) return;
        event.preventDefault();
        open();
      }}
    >
      {children}
    </a>
  );
}

/** `kn.stat` in a view: a KPI tile with an optional delta (kn-dev spec p2/43). */
export function StatNode({ props, model = DEFAULT_MODEL, dispatch }: ViewComponentProps<RenderModelStat>): ReactNode {
  const t = useT();
  const testId = 'kn-stat';
  const label = typeof props.label === 'string' ? props.label : '';
  const caption = typeof props.caption === 'string' && props.caption !== '' ? props.caption : null;
  const { value, compare, delta: change } = model;
  const link = model.link ?? null;
  const against = typeof props.compareLabel === 'string' ? props.compareLabel : t('blocks.stat.vsPrevious');
  let deltaText: string | null = null;
  if (change !== null) {
    const amount =
      change.shown === 'percent' && change.percentText !== null
        ? t('blocks.stat.percent', { value: `${change.trend === 'up' ? '+' : ''}${change.percentText}` })
        : change.absoluteText;
    deltaText = t('blocks.stat.delta', { delta: amount, against });
  }
  const name = [label, value.text, deltaText, caption].filter((part) => part !== null).join(', ');

  return (
    <section
      data-testid={testId}
      aria-label={name}
      className={cn(
        'flex min-w-40 flex-col gap-1',
        props.variant === 'plain' ? 'kn-stat-plain' : 'rounded-md border border-border bg-surface p-3',
      )}
    >
      {link === null ? (
        <span data-testid={`${testId}-label`} className="text-muted-fg text-sm">
          {label}
        </span>
      ) : (
        <LabelLink testId={`${testId}-label`} link={link} open={() => dispatch('open')}>
          {label}
        </LabelLink>
      )}
      <span data-testid={`${testId}-value`} className="font-semibold text-2xl tabular-nums">
        {value.text}
      </span>
      {value.readable ? null : (
        <span data-testid={`${testId}-not-a-number`} className="text-muted-fg text-xs">
          {t('blocks.stat.notANumber')}
        </span>
      )}
      {compare === 'pending' ? <Skeleton testId={`${testId}-delta-loading`} className="h-4 w-24" /> : null}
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
      {caption === null ? null : (
        <span data-testid={`${testId}-caption`} className="text-muted-fg text-xs">
          {caption}
        </span>
      )}
    </section>
  );
}
