/**
 * `kn.accordion` and `kn.accordion-item`, the web renderers (kn-dev spec p2/44 R15–R18): the
 * WAI-ARIA accordion pattern. The core keeps which items are open (and stores them with
 * `persist`), and puts only an open item's children in the tree; an item sends `toggle`.
 * Without a model (the builder's canvas, R8) every item shows open.
 */
import type { RenderModelAccordion, RenderModelAccordionItem } from '@kn/protocol';
import { cn, Icon } from '@kn/ui';
import { createElement, type KeyboardEvent, type ReactNode } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { rovingIndex } from './keys.ts';
import { useSizeClass } from './useSizeClass.ts';

const TRIGGER = 'kn-accordion-trigger';

/** `kn.accordion` in a view. */
export function AccordionNode({ props, slots }: ViewComponentProps<RenderModelAccordion>): ReactNode {
  const label = typeof props.label === 'string' && props.label !== '' ? props.label : undefined;
  return (
    <div
      data-testid="kn-accordion"
      {...(label === undefined ? {} : { role: 'group', 'aria-label': label })}
      className="flex flex-col divide-y divide-border rounded-md border border-border"
    >
      {slots.items}
    </div>
  );
}

/** Down and Up move between the accordion's titles, Home and End go to the ends (R17). */
function onTriggerKey(event: KeyboardEvent<HTMLButtonElement>): void {
  const root = event.currentTarget.closest('[data-testid="kn-accordion"]');
  if (root === null) return;
  const triggers = [...root.querySelectorAll<HTMLButtonElement>(`[data-testid="${TRIGGER}"]`)];
  const next = rovingIndex(event.key, triggers.indexOf(event.currentTarget), triggers.length, 'vertical');
  if (next === null) return;
  event.preventDefault();
  triggers[next]?.focus();
}

/** `kn.accordion-item` in a view. */
export function AccordionItemNode({
  nodeId,
  props,
  model,
  slots,
  dispatch,
}: ViewComponentProps<RenderModelAccordionItem>): ReactNode {
  const [ref, size] = useSizeClass<HTMLDivElement>();
  const open = model?.open ?? true;
  const level = model?.headingLevel ?? 3;
  const region = model?.region ?? true;
  const title = typeof props.title === 'string' ? props.title : '';
  const summary = typeof props.summary === 'string' && props.summary !== '' ? props.summary : null;
  const buttonId = `kn-accordion-${nodeId}`;
  const contentId = `kn-accordion-${nodeId}-panel`;
  const button = (
    <button
      type="button"
      id={buttonId}
      data-testid={TRIGGER}
      aria-expanded={open}
      aria-controls={contentId}
      onKeyDown={onTriggerKey}
      onClick={() => {
        if (model !== undefined) dispatch('toggle');
      }}
      className={cn(
        'flex w-full gap-2 px-3 py-2 text-start font-medium text-sm hover:bg-muted',
        size === 'compact' ? 'flex-col items-start' : 'items-center',
      )}
    >
      <span className="flex items-center gap-2">
        <Icon name={open ? 'chevron-down' : 'chevron-right'} className="rtl:-scale-x-100" />
        <span>{title}</span>
      </span>
      {summary === null ? null : <span className="font-normal text-muted-fg">{summary}</span>}
    </button>
  );
  return (
    <div
      ref={ref}
      data-testid="kn-accordion-item"
      data-key={typeof props.key === 'string' ? props.key : ''}
      data-open={open}
    >
      {createElement(`h${level}`, { className: 'm-0' }, button)}
      {open ? (
        <div
          id={contentId}
          {...(region ? { role: 'region', 'aria-labelledby': buttonId } : {})}
          className="flex flex-col gap-3 px-3 pb-3"
        >
          {slots.children}
        </div>
      ) : null}
    </div>
  );
}
