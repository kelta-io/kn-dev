/**
 * `kn.timeline`, the web renderer (kn-dev spec p2/44 R32–R36): dated entries grouped by day, from
 * the core's model (`render-models/kn.timeline.v1`, `timelineEntries`). Show more is `more`, which
 * shows more of the rows already read; choosing an entry is `select {key}`. In activity mode it is
 * the record page's activity timeline of the record in context (`ActivityTimeline`).
 */
import type { RenderModelTimeline } from '@kn/protocol';
import { Button, cn, ErrorMessage, Icon, Skeleton, useT } from '@kn/ui';
import { lazy, type ReactNode, Suspense } from 'react';
import { useSizeClass } from '../layout/useSizeClass.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Ready = Extract<RenderModelTimeline, { data: 'ready' }>;
type Entry = Ready['groups'][number]['entries'][number];

const Activity = lazy(async () => ({ default: (await import('./ActivityTimeline.tsx')).ActivityTimeline }));

const TONE_ICON: Readonly<Record<string, string>> = {
  info: 'info',
  success: 'check',
  warning: 'triangle-alert',
  danger: 'circle-alert',
  neutral: 'circle',
};
const TONE_CLASS: Readonly<Record<string, string>> = {
  info: 'text-primary',
  success: 'text-success',
  warning: 'text-warning',
  danger: 'text-danger',
  neutral: 'text-muted-fg',
};

function EntryBody({ entry, rail }: { readonly entry: Entry; readonly rail: boolean }): ReactNode {
  const tone = entry.tone ?? 'neutral';
  const time = (
    <time dateTime={entry.time} title={entry.timeText} className="text-muted-fg text-xs">
      {entry.relative ?? entry.timeText}
    </time>
  );
  return (
    <div className={cn('flex gap-3', rail ? 'items-start' : 'flex-col')}>
      {rail ? <span className="w-24 shrink-0 pt-0.5 text-end">{time}</span> : null}
      <Icon
        name={entry.icon ?? TONE_ICON[tone] ?? 'circle'}
        label={entry.toneLabel}
        className={cn('mt-0.5', TONE_CLASS[tone], rail ? '' : 'hidden')}
      />
      <div className="flex min-w-0 flex-col gap-0.5">
        <span className="font-medium text-sm">{entry.title ?? ''}</span>
        {entry.detail === null || entry.detail === undefined ? null : (
          <span className="text-muted-fg text-sm">{entry.detail}</span>
        )}
        {entry.actor === null || entry.actor === undefined ? null : (
          <span className="text-muted-fg text-xs">{entry.actor}</span>
        )}
        {rail ? null : time}
      </div>
    </div>
  );
}

/** `kn.timeline` in a view. */
export function TimelineNode({ model, dispatch }: ViewComponentProps<RenderModelTimeline>): ReactNode {
  const t = useT();
  const [ref, size] = useSizeClass<HTMLDivElement>();
  if (model === undefined || (model.mode === 'source' && model.data === 'pending')) {
    return <Skeleton testId="kn-timeline-loading" className="h-24 w-full" />;
  }
  if (model.mode === 'activity') {
    // `data: none`: no record in context, or a system collection.
    return model.data === 'none' ? null : (
      <div data-testid="kn-timeline">
        <Suspense fallback={<Skeleton className="h-24 w-full" />}>
          <Activity model={model} dispatch={dispatch} />
        </Suspense>
      </div>
    );
  }
  if (model.data === 'error') {
    return (
      <ErrorMessage
        testId="kn-timeline-error"
        title={t('blocks.error.title')}
        onRetry={() => dispatch('$retry')}
        retryLabel={t('blocks.view.retry')}
      />
    );
  }
  const ready = model as Ready;
  const rail = size !== 'compact';
  return (
    <div ref={ref} data-testid="kn-timeline" className="flex flex-col gap-3">
      {ready.empty ? (
        <p data-testid="kn-timeline-empty" className="m-0 text-muted-fg text-sm">
          {ready.emptyText}
        </p>
      ) : (
        <ol aria-label={ready.label} className="m-0 flex list-none flex-col gap-4 p-0">
          {ready.groups.map((group) => (
            <li key={group.day} data-testid="kn-timeline-day" className="flex flex-col gap-2">
              <h3 className="m-0 font-semibold text-muted-fg text-xs">{group.label}</h3>
              <ol className={cn('m-0 flex list-none flex-col gap-2 p-0', rail ? 'border-border border-s ps-3' : '')}>
                {group.entries.map((entry) => (
                  <li key={entry.key} data-testid="kn-timeline-entry" data-key={entry.key}>
                    {ready.selectable ? (
                      <button
                        type="button"
                        aria-pressed={ready.selected === entry.key}
                        aria-description={entry.timeText}
                        onClick={() => dispatch('select', { key: entry.key })}
                        className={cn(
                          'w-full rounded p-1 text-start hover:bg-muted',
                          ready.selected === entry.key ? 'bg-muted' : '',
                        )}
                      >
                        <EntryBody entry={entry} rail={rail} />
                      </button>
                    ) : (
                      <EntryBody entry={entry} rail={rail} />
                    )}
                  </li>
                ))}
              </ol>
            </li>
          ))}
        </ol>
      )}
      {ready.more.remaining > 0 ? (
        <div>
          <Button testId="kn-timeline-more" variant="secondary" size="sm" onClick={() => dispatch('more')}>
            {ready.moreLabel}
          </Button>
        </div>
      ) : null}
    </div>
  );
}
