import type { RenderModelSliderInput } from '@kn/protocol';
import { cn, Label } from '@kn/ui';
import { type KeyboardEvent, type PointerEvent, type ReactNode, useId, useRef } from 'react';
import { useSizeClass } from '../layout/useSizeClass.tsx';
import { notReady } from '../value-input/shared.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

/** The keys the core moves the slider by (R8); the renderer only forwards them. */
const KEYS = new Set(['ArrowRight', 'ArrowLeft', 'ArrowUp', 'ArrowDown', 'PageUp', 'PageDown', 'Home', 'End']);

type Ready = Extract<RenderModelSliderInput, { status: 'ready' }>;

/**
 * `kn.slider-input` (kn-dev spec p2/45 R5, R7, R8): a WAI-ARIA slider over the core's model. A key
 * is `key {key, rtl}`: the core moves the value at once (`aria-valuenow`) and writes it after a
 * 300 ms pause. A drag sends `drag {value}` with the pointer's raw value and `release` once; the
 * number field sends `change {value}` on Enter or blur. The core snaps every value to the step.
 */
export function SliderInputNode(node: ViewComponentProps<RenderModelSliderInput>): ReactNode {
  const pending = notReady(node.model, 'kn-slider-input');
  if (pending !== undefined || node.model?.status !== 'ready') return pending ?? null;
  return <SliderInputReady {...node} model={node.model} />;
}

function SliderInputReady({
  model,
  dispatch,
}: ViewComponentProps<RenderModelSliderInput> & { readonly model: Ready }): ReactNode {
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const track = useRef<HTMLDivElement>(null);
  const dragging = useRef(false);
  const size = useSizeClass(root);
  const ready = model;
  const compact = size === 'compact';
  const percent = `${ready.position * 100}%`;

  const raw = (event: PointerEvent<HTMLElement>): number | null => {
    const box = track.current?.getBoundingClientRect();
    if (box === undefined || box.width === 0) return null;
    const rtl = root.current !== null && getComputedStyle(root.current).direction === 'rtl';
    const offset = rtl ? box.right - event.clientX : event.clientX - box.left;
    const fraction = Math.min(1, Math.max(0, offset / box.width));
    return ready.min + fraction * (ready.max - ready.min);
  };
  const onKeyDown = (event: KeyboardEvent<HTMLElement>) => {
    if (!KEYS.has(event.key) || ready.disabled) return;
    event.preventDefault();
    const rtl = root.current !== null && getComputedStyle(root.current).direction === 'rtl';
    dispatch('key', { key: event.key, rtl });
  };
  const onPointerDown = (event: PointerEvent<HTMLElement>) => {
    if (ready.disabled) return;
    dragging.current = true;
    event.currentTarget.setPointerCapture?.(event.pointerId);
    const value = raw(event);
    if (value !== null) dispatch('drag', { value });
  };
  const onPointerMove = (event: PointerEvent<HTMLElement>) => {
    if (!dragging.current) return;
    const value = raw(event);
    if (value !== null) dispatch('drag', { value });
  };
  const onPointerUp = () => {
    if (!dragging.current) return;
    dragging.current = false;
    dispatch('release');
  };
  const commitNumber = (text: string) => dispatch('change', { value: text.trim() === '' ? null : text });

  return (
    <div ref={root} data-testid="kn-slider-input" className="flex flex-col gap-1">
      <Label id={`${id}-label`} required={ready.required}>
        {ready.label}
      </Label>
      <div className={cn('flex gap-3', compact ? 'flex-col items-stretch' : 'items-center')}>
        <div
          ref={track}
          className={cn('relative flex-1 touch-none', compact ? 'h-11' : 'h-6')}
          onPointerDown={onPointerDown}
          onPointerMove={onPointerMove}
          onPointerUp={onPointerUp}
          onPointerCancel={onPointerUp}
        >
          <div className="absolute inset-x-0 top-1/2 h-1 -translate-y-1/2 rounded-full bg-muted" />
          <div
            className="absolute top-1/2 h-1 -translate-y-1/2 rounded-full bg-primary start-0"
            style={{ width: percent }}
          />
          <div
            role="slider"
            tabIndex={ready.disabled ? -1 : 0}
            data-testid="kn-slider-input-thumb"
            aria-labelledby={`${id}-label`}
            aria-valuemin={ready.min}
            aria-valuemax={ready.max}
            aria-valuenow={ready.now}
            {...(ready.valueText === null ? {} : { 'aria-valuetext': ready.valueText })}
            {...(ready.disabled ? { 'aria-disabled': true } : {})}
            {...(ready.help ? { 'aria-describedby': `${id}-help` } : {})}
            onKeyDown={onKeyDown}
            className={cn(
              'absolute top-1/2 -translate-x-1/2 -translate-y-1/2 rounded-full border-2 border-primary bg-bg focus-visible:outline-2 focus-visible:outline-ring rtl:translate-x-1/2',
              compact ? 'size-11' : 'size-5',
            )}
            style={{ insetInlineStart: percent }}
          />
          {ready.marks.map((mark) => (
            <span
              key={mark.value}
              aria-hidden="true"
              className="absolute top-full -translate-x-1/2 text-muted-fg text-xs rtl:translate-x-1/2"
              style={{ insetInlineStart: `${mark.position * 100}%` }}
            >
              {mark.label}
            </span>
          ))}
        </div>
        {ready.showInput ? (
          <input
            key={String(ready.value)}
            type="number"
            data-testid="kn-slider-input-number"
            aria-label={ready.numberLabel}
            className={cn(
              'rounded-md border border-input-border bg-bg px-2 py-1 text-sm',
              compact ? 'min-h-11 w-full' : 'w-24',
            )}
            min={ready.min}
            max={ready.max}
            step={ready.step}
            defaultValue={ready.value === null ? '' : String(ready.value)}
            disabled={ready.disabled}
            onBlur={(event) => commitNumber(event.currentTarget.value)}
            onKeyDown={(event) => {
              if (event.key === 'Enter') commitNumber(event.currentTarget.value);
            }}
          />
        ) : null}
      </div>
      {ready.help ? (
        <p id={`${id}-help`} className="text-muted-fg text-xs">
          {ready.help}
        </p>
      ) : null}
      {ready.error ? (
        <p role="alert" className="text-danger text-xs">
          {ready.error}
        </p>
      ) : null}
    </div>
  );
}
