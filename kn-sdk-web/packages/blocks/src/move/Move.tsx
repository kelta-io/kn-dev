/**
 * What the three surfaces share of a move (kn-dev spec p8/31 R6-R9): the frame with its note,
 * assertive alert and Undo bar, the "Move…" menu and dialog, and focus back on the item. The core
 * owns every text and value; this draws them and sends the events.
 */
import type { RenderModelIntervalTreeMoving, RenderModelIntervalTreeUndo } from '@kn/protocol';
import { Button, Dialog, Icon, Menu, type MenuItem, useT } from '@kn/ui';
import { type ReactNode, useEffect, useRef } from 'react';
import { CoreFieldControl } from '../CoreFieldControl.tsx';
import { useSizeClass } from '../layout/useSizeClass.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Dispatch = ViewComponentProps['dispatch'];

export interface MoveModel {
  readonly note?: string | undefined;
  readonly lanesTruncated?: string | undefined;
  readonly undo?: RenderModelIntervalTreeUndo | undefined;
  readonly moving?: RenderModelIntervalTreeMoving | undefined;
}

/** The trigger of an item's menu: where focus goes back to after its dialog. */
export function MoveMenu({
  itemKey,
  label,
  items,
  testId,
}: {
  readonly itemKey: string;
  /** The trigger's accessible name. */
  readonly label: string;
  readonly items: readonly MenuItem[];
  readonly testId: string;
}): ReactNode {
  return (
    <span data-no-drag="" className="inline-flex shrink-0">
      <Menu
        items={items}
        trigger={
          <Button
            variant="ghost"
            size="icon"
            testId={testId}
            aria-label={label}
            data-move-trigger={itemKey}
            className="min-h-11 min-w-11"
          >
            <Icon name="ellipsis" />
          </Button>
        }
      />
    </span>
  );
}

function MoveDialog({
  moving,
  dispatch,
  testId,
}: {
  readonly moving: RenderModelIntervalTreeMoving;
  readonly dispatch: Dispatch;
  readonly testId: string;
}): ReactNode {
  return (
    <Dialog
      open
      testId={testId}
      title={moving.title}
      onOpenChange={(open) => {
        if (!open) dispatch('moveCancel');
      }}
    >
      <form
        noValidate
        className="flex flex-col gap-3"
        onSubmit={(event) => {
          event.preventDefault();
          dispatch('moveConfirm');
        }}
      >
        {moving.controls.map((control) => (
          <CoreFieldControl
            key={control.field}
            control={control}
            dispatch={(name, payload) => dispatch(name === 'search' ? 'moveSearch' : 'moveChange', payload)}
          />
        ))}
        <div className="flex justify-end gap-2">
          <Button type="button" variant="secondary" className="min-h-11" onClick={() => dispatch('moveCancel')}>
            {moving.cancelLabel}
          </Button>
          <Button type="submit" className="min-h-11" testId={`${testId}-confirm`}>
            {moving.confirmLabel}
          </Button>
        </div>
      </form>
    </Dialog>
  );
}

export function MoveFrame({
  testId,
  errorTestId = `${testId}-move-error`,
  model,
  error,
  dispatch,
  children,
}: {
  readonly testId: string;
  readonly errorTestId?: string;
  readonly model: MoveModel;
  readonly error: string | undefined;
  readonly dispatch: Dispatch;
  /** `drag`: not at compact, where "Move…" is the only way (R21). */
  readonly children: (drag: boolean) => ReactNode;
}): ReactNode {
  const t = useT();
  const [root, size] = useSizeClass<HTMLDivElement>();
  const moving = model.moving?.key;
  const opened = useRef<string | undefined>(undefined);

  // Focus returns to the item, which the move may have drawn elsewhere (R9).
  useEffect(() => {
    if (moving !== undefined) {
      opened.current = moving;
      return undefined;
    }
    const key = opened.current;
    if (key === undefined) return undefined;
    opened.current = undefined;
    // After the dialog's own focus handling.
    const timer = setTimeout(() => {
      const triggers = root.current?.querySelectorAll<HTMLElement>('[data-move-trigger]') ?? [];
      [...triggers].find((trigger) => trigger.dataset.moveTrigger === key)?.focus();
    }, 0);
    return () => clearTimeout(timer);
  }, [moving, root]);

  return (
    <div ref={root} className="min-w-0">
      {model.note === undefined ? null : (
        <p data-testid={`${testId}-move-note`} className="m-0 mb-2 text-muted-fg text-sm">
          {model.note}
        </p>
      )}
      {model.lanesTruncated === undefined ? null : (
        <p data-testid={`${testId}-lanes-truncated`} className="m-0 mb-2 text-muted-fg text-sm">
          {model.lanesTruncated}
        </p>
      )}
      <div aria-live="assertive">
        {error === undefined ? null : (
          <div
            data-testid={errorTestId}
            className="mb-2 flex items-center justify-between gap-2 rounded-md border border-danger p-2 text-sm"
          >
            <span>{error}</span>
            <Button
              variant="ghost"
              size="icon"
              className="min-h-11 min-w-11"
              aria-label={t('blocks.move.dismiss')}
              onClick={() => dispatch('dismissMoveError')}
            >
              <Icon name="x" />
            </Button>
          </div>
        )}
      </div>
      {children(size !== 'compact')}
      <div role="status" className="sticky bottom-2 z-30">
        {model.undo === undefined ? null : (
          <div
            data-testid={`${testId}-undo`}
            className="mt-2 ml-auto flex w-fit max-w-full items-center gap-2 rounded-lg border border-border bg-surface py-1 pr-1 pl-4 text-fg text-sm shadow-e3"
          >
            <span className="min-w-0">{model.undo.text}</span>
            <Button variant="secondary" size="sm" className="min-h-11 min-w-11" onClick={() => dispatch('undoMove')}>
              {model.undo.label}
            </Button>
            <Button
              variant="ghost"
              size="icon"
              className="min-h-11 min-w-11"
              aria-label={model.undo.dismissLabel}
              onClick={() => dispatch('dismissUndo')}
            >
              <Icon name="x" />
            </Button>
          </div>
        )}
      </div>
      {model.moving === undefined ? null : (
        <MoveDialog moving={model.moving} dispatch={dispatch} testId={`${testId}-move-dialog`} />
      )}
    </div>
  );
}
