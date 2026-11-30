import type { RenderModelScanInput } from '@kn/protocol';
import { Button, cn, ErrorMessage, Label } from '@kn/ui';
import { type ReactNode, useId, useRef } from 'react';
import { useSizeClass } from '../layout/useSizeClass.tsx';
import { Announce, notReady } from '../value-input/shared.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Ready = Extract<RenderModelScanInput, { status: 'ready' }>;

/**
 * `kn.scan-input` (kn-dev spec p2/45 R29–R31) over the core's model. The scan button shows only
 * where the host offers a scanner (`scanStart`: the core asks the host's `Scanner` port); the
 * manual field sends `submit {text}` on Enter. The core trims, checks the pattern, writes in one
 * commit and runs the node's `scan` event, and announces the result in the polite live region.
 * At compact the scan button comes first, full width; wider, the manual field comes first.
 */
export function ScanInputNode(node: ViewComponentProps<RenderModelScanInput>): ReactNode {
  const pending = notReady(node.model, 'kn-scan-input');
  if (pending !== undefined || node.model?.status !== 'ready') return pending ?? null;
  return <ScanInputReady {...node} model={node.model} />;
}

function ScanInputReady({
  model,
  dispatch,
}: ViewComponentProps<RenderModelScanInput> & { readonly model: Ready }): ReactNode {
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const size = useSizeClass(root);
  const ready = model;
  const compact = size === 'compact';
  const describedBy = [ready.help ? `${id}-help` : null, ready.error ? `${id}-error` : null].filter(Boolean).join(' ');

  const scan = ready.scanner ? (
    <Button
      testId="kn-scan-input-scan"
      variant="secondary"
      className={cn(compact ? 'min-h-11 w-full' : null)}
      disabled={ready.disabled || ready.scanning}
      onClick={() => dispatch('scanStart')}
    >
      {ready.scanLabel}
    </Button>
  ) : null;
  const manual = ready.manual ? (
    <input
      key={ready.value ?? ''}
      id={id}
      type="text"
      data-testid="kn-scan-input-manual"
      aria-labelledby={`${id}-label`}
      {...(describedBy === '' ? {} : { 'aria-describedby': describedBy })}
      {...(ready.error ? { 'aria-invalid': true } : {})}
      defaultValue={ready.value ?? ''}
      disabled={ready.disabled}
      autoComplete="off"
      className={cn(
        'flex-1 rounded-md border border-input-border bg-bg px-2 py-1 text-sm',
        compact ? 'min-h-11' : null,
      )}
      onKeyDown={(event) => {
        if (event.key === 'Enter') {
          event.preventDefault();
          dispatch('submit', { text: event.currentTarget.value });
        }
      }}
    />
  ) : null;

  return (
    <div ref={root} data-testid="kn-scan-input" className="flex flex-col gap-1">
      <Label id={`${id}-label`} htmlFor={id} required={ready.required}>
        {ready.label}
      </Label>
      {ready.unavailableText === null ? (
        <div className={cn('flex gap-2', compact ? 'flex-col' : 'items-center')}>
          {compact ? scan : manual}
          {compact ? manual : scan}
        </div>
      ) : (
        <ErrorMessage title={ready.unavailableText} />
      )}
      {ready.help ? (
        <p id={`${id}-help`} className="text-muted-fg text-xs">
          {ready.help}
        </p>
      ) : null}
      {ready.error ? (
        <p id={`${id}-error`} role="alert" className="text-danger text-xs">
          {ready.error}
        </p>
      ) : null}
      <Announce text={ready.announce} />
    </div>
  );
}
