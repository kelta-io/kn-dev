import type { RenderModelSignatureInput } from '@kn/protocol';
import { Button, Field, Input, Skeleton, useT } from '@kn/ui';
import { type PointerEvent, type ReactNode, useId, useRef, useState } from 'react';
import { useSizeClass } from '../layout/useSizeClass.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

export interface SignatureInputProps {
  /** The pad's accessible name. */
  readonly label: string;
  /** What the signer agrees to: shown above the pad, and its accessible description. */
  readonly consent?: string;
  /** A JSON field of the record that receives `{attachment, sha256, method}`. */
  readonly field?: string;
  /** Offer "Type your name" (default true). */
  readonly typed?: boolean;
  /** The record to sign; default the enclosing record detail or form. */
  readonly record?: { readonly collection: string; readonly id: string };
  /** The ink Sign needs, in the pad's widths (default 0.15). */
  readonly minInk?: number;
}

/** A renderer-side stroke is sent at most this long (the core's bound). */
const MAX_POINTS = 1000;
/** The pad's size when the host cannot measure it. */
const FALLBACK = { width: 600, height: 200 };

type Point = readonly [number, number];

function sizeOf(element: HTMLElement | null): { width: number; height: number } {
  const rect = element?.getBoundingClientRect();
  return rect === undefined || rect.width < 1 || rect.height < 1
    ? FALLBACK
    : { width: Math.round(rect.width), height: Math.round(rect.height) };
}

function pathOf(points: readonly (readonly number[])[]): string {
  return points.map((point) => `${point[0] ?? 0},${point[1] ?? 0}`).join(' ');
}

/**
 * `kn.signature-input` in a view (kn-dev spec p2/45 R12–R19): the core keeps the strokes and runs
 * the signing (the `Ink` port's PNG, kn-files' create, the presigned upload, the completion and
 * the field's link); this draws `render-models/kn.signature-input.v1` and sends `stroke`, `clear`,
 * `typed`, `name`, `sign` and `view`. Only the stroke in progress is the block's own; a finished
 * stroke goes to the core, which thins and simplifies it. Pointer, touch and stylus draw, and the
 * pad alone suppresses scrolling (`touch-action: none`).
 */
export function SignatureInputNode({
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelSignatureInput>): ReactNode {
  const t = useT();
  const consentId = useId();
  const nameId = useId();
  const root = useRef<HTMLDivElement>(null);
  const pad = useRef<HTMLDivElement>(null);
  const size = useSizeClass(root);
  const [drawing, setDrawing] = useState<readonly Point[] | null>(null);
  const { label, consent } = props as unknown as SignatureInputProps;
  if (model === undefined || model.status === 'noRecord') {
    return null;
  }
  if (model.status !== 'ready') {
    return (
      <div ref={root} data-testid="kn-signature-input" className="flex flex-col gap-2">
        {model.status === 'loading' ? (
          <Skeleton className="aspect-[3/1] w-full max-w-[600px]" testId="kn-signature-status" />
        ) : (
          <p data-testid="kn-signature-status" className="text-muted-fg text-sm">
            {model.text ??
              t(model.status === 'saveFirst' ? 'blocks.signature.saveFirst' : 'blocks.signature.unavailable')}
          </p>
        )}
      </div>
    );
  }
  const canSign = model.canSign === true;
  const typed = model.typed === true;
  const busy = model.busy === true;
  const strokes = model.strokes ?? [];
  const current = model.current ?? null;
  const failure = model.failure ?? null;

  const point = (event: PointerEvent<HTMLDivElement>): Point => {
    const rect = event.currentTarget.getBoundingClientRect();
    const x = rect.width > 0 ? (event.clientX - rect.left) / rect.width : 0;
    const y = rect.height > 0 ? (event.clientY - rect.top) / rect.height : 0;
    return [Math.min(1, Math.max(0, x)), Math.min(1, Math.max(0, y))];
  };
  const down = (event: PointerEvent<HTMLDivElement>) => {
    if (!canSign || typed || busy) return;
    event.preventDefault();
    event.currentTarget.setPointerCapture?.(event.pointerId);
    setDrawing([point(event)]);
  };
  const move = (event: PointerEvent<HTMLDivElement>) => {
    if (drawing === null) return;
    const next = point(event);
    const last = drawing[drawing.length - 1];
    if (drawing.length >= MAX_POINTS) return;
    if (last !== undefined && Math.hypot(next[0] - last[0], next[1] - last[1]) < 0.002) return;
    setDrawing([...drawing, next]);
  };
  const up = (event: PointerEvent<HTMLDivElement>) => {
    if (drawing === null) return;
    event.currentTarget.releasePointerCapture?.(event.pointerId);
    const { width, height } = sizeOf(pad.current);
    dispatch('stroke', { points: drawing, width, height });
    setDrawing(null);
  };

  const failureText = failure === null ? null : (failure.text ?? t('blocks.signature.failed'));
  const signLabel = busy
    ? t('blocks.signature.signing')
    : model.relink === true
      ? t('blocks.signature.relink')
      : t('blocks.signature.sign');
  const padClass =
    size === 'compact' ? 'relative aspect-[3/1] w-full' : 'relative aspect-[3/1] w-full max-w-[600px] max-h-[200px]';

  return (
    <div ref={root} data-testid="kn-signature-input" data-size-class={size} className="flex flex-col gap-3">
      {current === null ? null : (
        <div className="flex flex-wrap items-center gap-2">
          <p role="status" data-testid="kn-signature-current" className="text-sm">
            {current.text ?? t('blocks.signature.signedOn', { date: current.date })}
          </p>
          {current.canView ? (
            <Button variant="ghost" size="sm" testId="kn-signature-view" onClick={() => dispatch('view')}>
              {t('blocks.signature.view')}
            </Button>
          ) : null}
        </div>
      )}
      {canSign ? (
        <>
          {consent === undefined || consent === '' ? null : (
            <p id={consentId} className="text-sm">
              {consent}
            </p>
          )}
          {model.typedAllowed === true ? (
            <div>
              <Button
                variant="secondary"
                size="sm"
                testId="kn-signature-typed"
                aria-pressed={typed}
                disabled={busy}
                onClick={() => dispatch('typed', { on: !typed })}
              >
                {t('blocks.signature.type')}
              </Button>
            </div>
          ) : null}
          {typed ? (
            <Field id={nameId} label={t('blocks.signature.typedLabel')} testId="kn-signature-name">
              {(aria) => (
                <Input
                  {...aria}
                  type="text"
                  autoComplete="name"
                  value={model.name ?? ''}
                  disabled={busy}
                  onChange={(event) => dispatch('name', { text: event.target.value })}
                />
              )}
            </Field>
          ) : null}
          <div
            ref={pad}
            role="img"
            aria-label={label}
            {...(consent === undefined || consent === '' ? {} : { 'aria-describedby': consentId })}
            data-testid="kn-signature-pad"
            data-typed={typed}
            className={`${padClass} touch-none select-none overflow-hidden rounded-md border border-input-border bg-white`}
            onPointerDown={down}
            onPointerMove={move}
            onPointerUp={up}
            onPointerCancel={up}
          >
            {typed ? (
              <span
                aria-hidden
                className="absolute inset-0 flex items-center justify-center overflow-hidden px-4 text-3xl text-black"
                style={{ fontFamily: 'system-ui, sans-serif' }}
              >
                {model.name ?? ''}
              </span>
            ) : (
              <svg
                aria-hidden
                viewBox="0 0 1 1"
                preserveAspectRatio="none"
                className="absolute inset-0 h-full w-full"
              >
                {[...strokes, ...(drawing === null ? [] : [drawing])].map((stroke, index) =>
                  stroke.length === 1 ? (
                    <circle
                      // biome-ignore lint/suspicious/noArrayIndexKey: strokes only grow or clear
                      key={index}
                      cx={(stroke[0] as readonly number[])[0]}
                      cy={(stroke[0] as readonly number[])[1]}
                      r={0.004}
                      fill="black"
                    />
                  ) : (
                    <polyline
                      // biome-ignore lint/suspicious/noArrayIndexKey: strokes only grow or clear
                      key={index}
                      points={pathOf(stroke as readonly (readonly number[])[])}
                      fill="none"
                      stroke="black"
                      strokeWidth={2}
                      strokeLinecap="round"
                      strokeLinejoin="round"
                      vectorEffect="non-scaling-stroke"
                    />
                  ),
                )}
              </svg>
            )}
          </div>
          <div className="flex gap-2">
            {typed ? null : (
              <Button
                variant="secondary"
                testId="kn-signature-clear"
                disabled={model.canClear !== true}
                onClick={() => dispatch('clear')}
              >
                {t('blocks.signature.clear')}
              </Button>
            )}
            <Button
              testId="kn-signature-sign"
              disabled={model.canSubmit !== true}
              aria-busy={busy}
              onClick={() => dispatch('sign', sizeOf(pad.current))}
            >
              {signLabel}
            </Button>
          </div>
        </>
      ) : null}
      {model.conflict == null ? null : (
        <div role="alert" className="flex flex-col gap-2 rounded-md border border-border p-3 text-sm">
          <p className="font-medium">{model.conflict.title ?? t('blocks.signature.conflict')}</p>
          {model.conflict.description === null ? null : <p>{model.conflict.description}</p>}
          <div>
            <Button variant="secondary" size="sm" onClick={() => dispatch('reload')}>
              {model.conflict.reload ?? t('blocks.signature.reload')}
            </Button>
          </div>
        </div>
      )}
      {failureText === null ? null : (
        <p role="alert" data-testid="kn-signature-error" className="text-danger text-sm">
          {failureText}
        </p>
      )}
    </div>
  );
}

/** The descriptor's `codeExport` name (`@kn/blocks` `SignatureInput`). */
export { SignatureInputNode as SignatureInput };
