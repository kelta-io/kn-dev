/**
 * `kn.card`, the web renderer (kn-dev spec p2/44 R19, R20): a section labelled by its title, else
 * a plain group. With a route the title is the card's one link: an `href` from `BlocksNavigation`
 * for the browser's own link behaviour, and a plain click sent to the core as `open`, which
 * navigates.
 */
import type { RenderModelCard } from '@kn/protocol';
import { cn } from '@kn/ui';
import { createElement, type MouseEvent, type ReactNode, useId } from 'react';
import { useBlocks } from '../context.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { useSizeClass } from './useSizeClass.ts';

const plainClick = (event: MouseEvent) =>
  event.button === 0 && !event.metaKey && !event.ctrlKey && !event.shiftKey && !event.altKey;

/** `kn.card` in a view. */
export function CardNode({ props, model, slots, dispatch }: ViewComponentProps<RenderModelCard>): ReactNode {
  const { navigation } = useBlocks();
  const [ref, size] = useSizeClass<HTMLDivElement>();
  const titleId = useId();
  const title = typeof props.title === 'string' && props.title !== '' ? props.title : null;
  const description = typeof props.description === 'string' && props.description !== '' ? props.description : null;
  const link = model?.link ?? null;
  const level = model?.headingLevel ?? 3;
  const heading =
    title === null
      ? null
      : createElement(
          `h${level}`,
          { id: titleId, className: 'm-0 font-semibold text-base' },
          link === null ? (
            <span data-testid="kn-card-title">{title}</span>
          ) : (
            <a
              data-testid="kn-card-title"
              href={navigation.href(link.route, link.params)}
              className="text-primary underline-offset-2 hover:underline"
              onClick={(event) => {
                if (!plainClick(event)) return;
                event.preventDefault();
                dispatch('open');
              }}
            >
              {title}
            </a>
          ),
        );
  const body = (
    <>
      {heading === null && slots.actions === undefined ? null : (
        <div className={cn('flex gap-2', size === 'compact' ? 'flex-col' : 'items-start justify-between')}>
          <div className="flex flex-col gap-0.5">
            {heading}
            {description === null ? null : <p className="m-0 text-muted-fg text-sm">{description}</p>}
          </div>
          {slots.actions === undefined ? null : (
            <div data-testid="kn-card-actions" className="flex flex-wrap gap-2">
              {slots.actions}
            </div>
          )}
        </div>
      )}
      {heading === null && description !== null ? <p className="m-0 text-muted-fg text-sm">{description}</p> : null}
      {slots.children}
      {slots.footer === undefined ? null : <div className="border-border border-t pt-2">{slots.footer}</div>}
    </>
  );
  const className = cn(
    'flex flex-col gap-3 rounded-md border border-border p-3 text-fg',
    props.emphasis === 'filled' ? 'bg-muted' : 'bg-surface',
  );
  return (
    <div ref={ref}>
      {title === null ? (
        // biome-ignore lint/a11y/useSemanticElements: a card with no title is a plain group (R20).
        <div role="group" data-testid="kn-card" className={className}>
          {body}
        </div>
      ) : (
        <section data-testid="kn-card" aria-labelledby={titleId} className={className}>
          {body}
        </section>
      )}
    </div>
  );
}
