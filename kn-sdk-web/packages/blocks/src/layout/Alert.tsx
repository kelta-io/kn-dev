/**
 * `kn.alert`, the web renderer (kn-dev spec p2/44 R21–R24): a status or an alert by tone, with
 * an icon whose text names the tone, so it is never colour alone. The core decides the role and
 * whether it is dismissed (`dismiss` writes the state and the stored dismissal); a dismissed
 * alert is not drawn. Focus moves to what follows it.
 */
import type { RenderModelAlert } from '@kn/protocol';
import { cn, Icon } from '@kn/ui';
import { type ReactNode, useRef } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';
import { useSizeClass } from './useSizeClass.ts';

type Tone = RenderModelAlert['tone'];

const ICON: Readonly<Record<Tone, string>> = {
  info: 'info',
  success: 'check',
  warning: 'triangle-alert',
  danger: 'circle-alert',
};
// Kn-dev spec ops/ui-ledger R17: tinted per tone (the tone's 12% tint over the surface), with an
// icon and a bold title; the text stays `fg`.
const TONE_CLASS: Readonly<Record<Tone, string>> = {
  info: 'border-info bg-[color-mix(in_srgb,var(--kn-color-info)_12%,var(--kn-color-surface))]',
  success: 'border-success bg-[color-mix(in_srgb,var(--kn-color-success)_12%,var(--kn-color-surface))]',
  warning: 'border-warning bg-[color-mix(in_srgb,var(--kn-color-warning)_12%,var(--kn-color-surface))]',
  danger: 'border-danger bg-[color-mix(in_srgb,var(--kn-color-danger)_12%,var(--kn-color-surface))]',
};
const ICON_CLASS: Readonly<Record<Tone, string>> = {
  info: 'text-info',
  success: 'text-success',
  warning: 'text-warning',
  danger: 'text-danger',
};

/** Where focus goes when the alert leaves: its next focusable sibling, else the page's heading. */
function focusAfter(element: HTMLElement | null): void {
  const wrapper = element?.closest('[data-testid^="view-node-"]') ?? element;
  let next = wrapper?.nextElementSibling ?? null;
  while (next !== null) {
    const target = next.matches('a[href],button,input,select,textarea,[tabindex]')
      ? next
      : next.querySelector('a[href],button,input,select,textarea,[tabindex],h1,h2,h3,h4,h5,h6');
    if (target instanceof HTMLElement) {
      if (/^H[1-6]$/.test(target.tagName) && !target.hasAttribute('tabindex')) target.tabIndex = -1;
      target.focus();
      return;
    }
    next = next.nextElementSibling;
  }
}

/** `kn.alert` in a view. */
export function AlertNode({ props, model, slots, dispatch }: ViewComponentProps<RenderModelAlert>): ReactNode {
  const [ref, size] = useSizeClass<HTMLDivElement>();
  const own = useRef<HTMLDivElement | null>(null);
  if (model?.dismissed === true) return null;
  const tone: Tone =
    model?.tone ?? (['success', 'warning', 'danger'].includes(String(props.tone)) ? (props.tone as Tone) : 'info');
  const title = typeof props.title === 'string' && props.title !== '' ? props.title : null;
  const description = typeof props.description === 'string' && props.description !== '' ? props.description : null;
  return (
    <div ref={ref}>
      <div
        ref={own}
        data-testid="kn-alert"
        data-tone={tone}
        role={model?.role ?? 'status'}
        className={cn('flex gap-3 rounded-lg border-s-4 p-3 text-fg', TONE_CLASS[tone])}
      >
        <Icon name={ICON[tone]} label={model?.toneLabel ?? tone} className={cn('mt-0.5', ICON_CLASS[tone])} />
        <div
          className={cn('flex min-w-0 flex-1 gap-2', size === 'compact' ? 'flex-col' : 'items-start justify-between')}
        >
          <div className="flex flex-col gap-0.5">
            {title === null ? null : (
              <p data-testid="kn-alert-title" className="m-0 font-semibold text-sm">
                {title}
              </p>
            )}
            {description === null ? null : <p className="m-0 text-sm">{description}</p>}
          </div>
          {slots.actions === undefined ? null : <div className="flex flex-wrap gap-2">{slots.actions}</div>}
        </div>
        {model?.dismissible === true ? (
          <button
            type="button"
            data-testid="kn-alert-dismiss"
            aria-label={model.dismissLabel}
            className="self-start rounded p-1 hover:bg-muted"
            onClick={() => {
              focusAfter(own.current);
              dispatch('dismiss');
            }}
          >
            <Icon name="x" />
          </button>
        ) : null}
      </div>
    </div>
  );
}
