/**
 * `kn.stage-path`, the web renderer (kn-dev spec p2/44 R25–R31): the record's stages from the
 * core's model (`render-models/kn.stage-path.v1`). The core reads the stages, decides each step's
 * status and whether the caller may move the record, and sends the one `PATCH` of `move`; a block
 * draws the steps, sends `choose {key}` and `move`, and moves focus between steps.
 */
import type { RenderModelStagePath } from '@kn/protocol';
import { Button, cn, ErrorMessage, LiveRegion, Skeleton, useT, VisuallyHidden } from '@kn/ui';
import { type KeyboardEvent, type ReactNode, useRef, useState } from 'react';
import { ConfirmDialog } from '../ConfirmDialog.tsx';
import { rovingIndex } from '../layout/keys.ts';
import { useSizeClass } from '../layout/useSizeClass.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Ready = Extract<RenderModelStagePath, { status: 'ready' }>;
type Step = Ready['steps'][number];

const STATUS_CLASS: Readonly<Record<Step['status'], string>> = {
  complete: 'bg-primary/15 text-fg',
  current: 'bg-primary text-primary-fg',
  upcoming: 'bg-muted text-muted-fg',
  terminal: 'bg-muted text-muted-fg',
};

const isRtl = (element: Element): boolean => element.closest('[dir]')?.getAttribute('dir') === 'rtl';

function Steps({
  model,
  dispatch,
  vertical,
}: {
  readonly model: Ready;
  readonly dispatch: ViewComponentProps['dispatch'];
  readonly vertical: boolean;
}): ReactNode {
  const buttons = useRef<(HTMLButtonElement | null)[]>([]);
  const focusable = model.selected ?? model.steps[model.currentIndex ?? 0]?.key ?? model.steps[0]?.key;
  const onKey = (event: KeyboardEvent<HTMLButtonElement>, index: number) => {
    const next = rovingIndex(
      event.key,
      index,
      model.steps.length,
      vertical ? 'vertical' : 'horizontal',
      isRtl(event.currentTarget),
    );
    if (next === null) return;
    event.preventDefault();
    buttons.current[next]?.focus();
  };
  return (
    <ol className={cn('m-0 flex list-none gap-1 p-0', vertical ? 'flex-col' : 'overflow-x-auto')}>
      {model.steps.map((step, index) => {
        const chosen = model.selected === step.key;
        const look = cn(
          'flex items-center whitespace-nowrap rounded px-3 py-1.5 text-sm',
          STATUS_CLASS[step.status],
          chosen ? 'outline-2 outline-primary' : '',
          step.status === 'terminal' && index > 0 && model.steps[index - 1]?.status !== 'terminal' ? 'ms-3' : '',
        );
        const part = { 'data-testid': 'kn-stage-path-step', 'data-key': step.key, 'data-status': step.status };
        return (
          <li key={step.key} {...(step.status === 'current' ? { 'aria-current': 'step' as const } : {})}>
            {model.editable ? (
              <button
                {...part}
                ref={(element) => {
                  buttons.current[index] = element;
                }}
                type="button"
                aria-pressed={chosen}
                tabIndex={step.key === focusable ? 0 : -1}
                onKeyDown={(event) => onKey(event, index)}
                onClick={() => dispatch('choose', { key: step.key })}
                className={look}
              >
                {step.label}
              </button>
            ) : (
              <span {...part} className={look}>
                {step.label}
              </span>
            )}
            <VisuallyHidden>{model.statusTexts[step.status]}</VisuallyHidden>
          </li>
        );
      })}
    </ol>
  );
}

/** `kn.stage-path` in a view. */
export function StagePathNode({ props, model, dispatch }: ViewComponentProps<RenderModelStagePath>): ReactNode {
  const t = useT();
  const [ref, size] = useSizeClass<HTMLDivElement>();
  const [confirming, setConfirming] = useState(false);
  const [listOpen, setListOpen] = useState(false);
  if (model === undefined || model.status === 'loading') {
    return <Skeleton testId="kn-stage-path-loading" className="h-8 w-full" />;
  }
  if (model.status === 'error') {
    return (
      <div data-testid="kn-stage-path">
        <ErrorMessage
          testId="kn-stage-path-error"
          title={model.errorText}
          onRetry={() => dispatch('$retry')}
          retryLabel={model.retryLabel}
        />
      </div>
    );
  }
  const move = () => {
    if (props.confirm === true) setConfirming(true);
    else dispatch('move');
  };
  return (
    <div ref={ref} data-testid="kn-stage-path" className="flex flex-col gap-2">
      <nav aria-label={model.label}>
        {size === 'compact' ? (
          <div className="flex flex-col gap-2">
            <div className="flex items-center justify-between gap-2 text-sm">
              <span>{model.stepOf}</span>
              {model.editable ? (
                <Button variant="secondary" size="sm" aria-expanded={listOpen} onClick={() => setListOpen(!listOpen)}>
                  {t('blocks.stagePath.choose')}
                </Button>
              ) : null}
            </div>
            {listOpen ? <Steps model={model} dispatch={dispatch} vertical /> : null}
          </div>
        ) : (
          <Steps model={model} dispatch={dispatch} vertical={false} />
        )}
      </nav>
      {model.guidance === null ? null : (
        <p data-testid="kn-stage-path-guidance" className="m-0 text-muted-fg text-sm">
          {model.guidance}
        </p>
      )}
      {model.moveLabel === null ? null : (
        <div>
          <Button testId="kn-stage-path-move" size="sm" disabled={model.busy} onClick={move}>
            {model.moveLabel}
          </Button>
        </div>
      )}
      {model.errors === null || model.errors.length === 0 ? null : (
        <ul role="alert" className="m-0 flex list-none flex-col gap-1 p-0 text-danger text-sm">
          {model.errors.map((error) => (
            <li key={error}>{error}</li>
          ))}
        </ul>
      )}
      <LiveRegion message={model.announcement ?? ''} />
      {model.moveLabel === null ? null : (
        <ConfirmDialog
          open={confirming}
          onOpenChange={setConfirming}
          title={model.moveLabel}
          description={model.stepOf}
          confirmLabel={model.moveLabel}
          onConfirm={async () => dispatch('move')}
        />
      )}
    </div>
  );
}
