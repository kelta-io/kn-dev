import type { RenderModelToggleInput } from '@kn/protocol';
import { cn, Label, Switch } from '@kn/ui';
import { type ReactNode, useId, useRef } from 'react';
import { useSizeClass } from '../layout/useSizeClass.tsx';
import { notReady } from '../value-input/shared.tsx';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Ready = Extract<RenderModelToggleInput, { status: 'ready' }>;

/**
 * `kn.toggle-input` (kn-dev spec p2/45 R5, R6): a WAI-ARIA switch over the core's model. Space and
 * Enter toggle (Radix Switch); each change is `change {value}`, which the core writes to the state
 * entry or, inside a record form, to the field. At compact the label leads and the switch trails.
 */
export function ToggleInputNode(node: ViewComponentProps<RenderModelToggleInput>): ReactNode {
  const pending = notReady(node.model, 'kn-toggle-input');
  if (pending !== undefined || node.model?.status !== 'ready') return pending ?? null;
  return <ToggleInputReady {...node} model={node.model} />;
}

function ToggleInputReady({
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelToggleInput> & { readonly model: Ready }): ReactNode {
  const id = useId();
  const root = useRef<HTMLDivElement>(null);
  const size = useSizeClass(root);
  const on = model.value;
  const stateText = (on ? props.onLabel : props.offLabel) as string | undefined;
  const describedBy = [model.help ? `${id}-help` : null, model.error ? `${id}-error` : null].filter(Boolean).join(' ');
  return (
    <div ref={root} data-testid="kn-toggle-input" data-checked={String(on)} className="flex flex-col gap-1">
      <div
        className={cn(
          'flex items-center gap-3',
          size === 'compact' ? 'justify-between' : 'flex-row-reverse justify-end',
        )}
      >
        <Label id={`${id}-label`} htmlFor={id} required={model.required}>
          {model.label}
        </Label>
        <span className="inline-flex items-center gap-2">
          <Switch
            id={id}
            testId="kn-toggle-input-switch"
            data-checked={String(on)}
            checked={on}
            disabled={model.disabled}
            aria-labelledby={`${id}-label`}
            {...(describedBy === '' ? {} : { 'aria-describedby': describedBy })}
            {...(model.error ? { 'aria-invalid': true } : {})}
            onCheckedChange={(checked) => dispatch('change', { value: checked === true })}
          />
          {stateText === undefined ? null : (
            <span aria-hidden="true" className="text-muted-fg text-sm">
              {stateText}
            </span>
          )}
        </span>
      </div>
      {model.help ? (
        <p id={`${id}-help`} className="text-muted-fg text-xs">
          {model.help}
        </p>
      ) : null}
      {model.error ? (
        <p id={`${id}-error`} role="alert" className="text-danger text-xs">
          {model.error}
        </p>
      ) : null}
    </div>
  );
}
