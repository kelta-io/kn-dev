/**
 * `kn.wizard` 2.0.0 and `kn.wizard-step` 2.0.0, the web renderer (kn-dev spec p2/45 R32–R36,
 * p2/46 R25). The core decides everything: which step shows (only the current one is in the
 * `steps` slot), the checks Next and Submit run, the submit run and where a refused one returns.
 * This file draws the model, sends `next`, `back` and `submit`, moves focus to the new step's
 * heading with a polite announcement, and keeps Enter in a text input from submitting a form.
 */
import type { RenderModelWizard, RenderModelWizardStep } from '@kn/protocol';
import { Button, cn, LiveRegion, useT } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useEffect, useId, useRef, useState } from 'react';
import { useSizeClass } from '../layout/useSizeClass.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

const EMPTY: RenderModelWizard = {
  steps: [],
  index: 0,
  count: 0,
  key: null,
  title: null,
  first: true,
  last: false,
  invalid: [],
  message: null,
  refused: false,
};

/** Enter in a one-line input moves nothing and submits nothing (R36). */
function holdEnter(event: KeyboardEvent<HTMLDivElement>): void {
  if (event.key !== 'Enter') return;
  const target = event.target as HTMLElement;
  if (target instanceof HTMLInputElement && target.type !== 'checkbox' && target.type !== 'radio') {
    event.preventDefault();
  }
}

/** `kn.wizard` in a view: one step at a time over view state or the enclosing form. */
export function WizardNode({
  props,
  model = EMPTY,
  slots,
  dispatch,
  pending,
}: ViewComponentProps<RenderModelWizard>): ReactNode {
  const t = useT();
  const [root, size] = useSizeClass<HTMLElement>();
  const shown = useRef<string | null | undefined>(undefined);
  const [announced, setAnnounced] = useState('');
  const label = typeof props.label === 'string' ? props.label : '';
  const submitLabel = typeof props.submitLabel === 'string' ? props.submitLabel : t('blocks.wizard.submit');
  const position = t('blocks.wizard.position', { number: model.index + 1, total: model.count });

  useEffect(() => {
    const before = shown.current;
    shown.current = model.key;
    if (before === undefined || before === model.key) return;
    setAnnounced(t('blocks.wizard.announce', { position, title: model.title ?? '' }));
    // A refused submit focuses the field that holds the error (the core's `focus`), not the heading.
    if (model.refused) return;
    root.current?.querySelector<HTMLElement>('[data-testid="kn-wizard-step"] [data-wizard-heading]')?.focus();
  }, [model.key, model.title, model.refused, position, t, root.current?.querySelector]);

  const compact = size === 'compact';
  const current = model.steps[model.index];
  return (
    <section ref={root} data-testid="kn-wizard" aria-label={label} className="flex flex-col gap-4">
      <nav aria-label={t('blocks.wizard.steps')} data-testid="kn-wizard-indicator">
        {compact ? (
          <div className="flex flex-col gap-1" data-testid="kn-wizard-progress">
            <ol>
              <li aria-current="step" className="font-medium text-sm">
                {t('blocks.wizard.announce', { position, title: current?.title ?? '' })}
              </li>
            </ol>
            <div
              role="progressbar"
              aria-label={position}
              aria-valuemin={1}
              aria-valuemax={Math.max(model.count, 1)}
              aria-valuenow={model.index + 1}
              className="h-1.5 w-full overflow-hidden rounded-full bg-muted"
            >
              <div
                className="h-full bg-primary"
                style={{ width: `${model.count === 0 ? 0 : ((model.index + 1) / model.count) * 100}%` }}
              />
            </div>
          </div>
        ) : (
          <ol className="flex flex-wrap items-center gap-4">
            {model.steps.map((step, at) => (
              <li
                key={step.key}
                {...(step.state === 'current' ? { 'aria-current': 'step' as const } : {})}
                className="flex items-center gap-2 text-sm"
              >
                <span
                  aria-hidden="true"
                  className={cn(
                    'inline-flex size-7 items-center justify-center rounded-full border font-medium',
                    step.state === 'current' ? 'border-primary bg-primary text-primary-fg' : null,
                    step.state === 'done' ? 'border-primary text-primary' : null,
                    step.state === 'upcoming' ? 'border-border text-muted-fg' : null,
                  )}
                >
                  {at + 1}
                </span>
                <span className={step.state === 'current' ? 'font-medium text-fg' : 'text-muted-fg'}>
                  <span className="sr-only">
                    {t('blocks.wizard.position', { number: at + 1, total: model.count })}{' '}
                  </span>
                  {step.title}
                </span>
              </li>
            ))}
          </ol>
        )}
      </nav>
      <LiveRegion message={announced} />
      {model.message === null ? null : (
        <p role="alert" data-testid="kn-wizard-problem" className="text-danger text-sm">
          {t(model.message === 'invalid' ? 'blocks.wizard.invalid' : 'blocks.wizard.incomplete')}
        </p>
      )}
      {/* biome-ignore lint/a11y/noStaticElementInteractions: it only holds Enter back from the enclosing form. */}
      <div onKeyDown={holdEnter} aria-busy={pending ? 'true' : undefined}>
        {slots.steps}
      </div>
      <div
        className={cn(
          'flex items-center justify-between gap-2 border-border border-t bg-surface pt-3',
          compact ? 'sticky bottom-0 pb-3' : null,
        )}
      >
        {model.first ? (
          <span />
        ) : (
          <Button variant="secondary" testId="kn-wizard-back" disabled={pending} onClick={() => dispatch('back')}>
            {t('blocks.wizard.back')}
          </Button>
        )}
        {model.last ? (
          <Button
            testId="kn-wizard-submit"
            disabled={pending}
            aria-busy={pending ? 'true' : undefined}
            onClick={() => dispatch('submit')}
          >
            {submitLabel}
          </Button>
        ) : (
          <Button testId="kn-wizard-next" disabled={pending} onClick={() => dispatch('next')}>
            {t('blocks.wizard.next')}
          </Button>
        )}
      </div>
    </section>
  );
}

/** `kn.wizard-step`: the current step, headed by its title. */
export function WizardStepNode({ props, slots }: ViewComponentProps<RenderModelWizardStep>): ReactNode {
  const heading = useId();
  const title = typeof props.title === 'string' ? props.title : '';
  const key = typeof props.key === 'string' ? props.key : '';
  return (
    <section data-testid="kn-wizard-step" data-key={key} aria-labelledby={heading} className="flex flex-col gap-3">
      <h2 id={heading} tabIndex={-1} data-wizard-heading="" className="font-semibold text-lg outline-none">
        {title}
      </h2>
      {typeof props.description === 'string' ? <p className="text-muted-fg text-sm">{props.description}</p> : null}
      {slots.children}
    </section>
  );
}
