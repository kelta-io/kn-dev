/**
 * `kn.record-composer` (kn-dev spec p8/25 R23, R24): a renderer of
 * `render-models/kn.record-composer.v1`. The core holds the draft, runs the write and the upload
 * chain and decides what shows; this draws and sends events. The file chooser is a hidden input,
 * handed to the host through `UploadPickContext` as `kn.upload-button`'s.
 */
import type { RenderModelRecordComposer, RenderModelRecordFormControl } from '@kn/protocol';
import { Button, Input, useT } from '@kn/ui';
import { type ReactNode, useContext, useEffect, useRef } from 'react';
import { CoreFieldControl } from '../CoreFieldControl.tsx';
import { UploadPickContext } from '../upload-button/pick.ts';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

type Shown = Extract<RenderModelRecordComposer, { shown: true }>;
type Dispatch = ViewComponentProps['dispatch'];

const CONTROLS = 'input, textarea, [contenteditable="true"]';

/** Focuses the form's first control once it opens; a lazy editor is waited for. */
function useFocusOnExpand(expanded: boolean) {
  const form = useRef<HTMLFormElement>(null);
  useEffect(() => {
    const root = form.current;
    if (!expanded || root === null || root.contains(document.activeElement)) return;
    const focus = (): boolean => {
      const first = root.querySelector<HTMLElement>(CONTROLS);
      first?.focus();
      return first !== null;
    };
    if (focus()) return;
    const watcher = new MutationObserver(() => {
      if (focus()) watcher.disconnect();
    });
    watcher.observe(root, { childList: true, subtree: true, attributes: true });
    return () => watcher.disconnect();
  }, [expanded]);
  return form;
}

function Attach({
  attach,
  dispatch,
}: {
  readonly attach: NonNullable<Shown['attach']>;
  readonly dispatch: Dispatch;
}): ReactNode {
  const t = useT();
  const offer = useContext(UploadPickContext);
  const input = useRef<HTMLInputElement>(null);
  const failure =
    attach.failure === null ? null : (attach.failure.text ?? t(attach.failure.key ?? 'blocks.upload.failed'));
  const done = attach.done === null ? null : (attach.done.text ?? t('blocks.upload.done', { name: attach.done.name }));
  return (
    <div className="flex flex-col items-start gap-1">
      <input
        ref={input}
        data-testid="composer-attach-input"
        type="file"
        className="sr-only"
        tabIndex={-1}
        aria-hidden
        onChange={(event) => {
          const files = Array.from(event.currentTarget.files ?? []).slice(0, 1);
          event.currentTarget.value = '';
          if (files.length > 0 && offer !== null) {
            offer(files);
            dispatch('attach');
          }
        }}
      />
      <Button
        type="button"
        testId="composer-attach"
        size="sm"
        variant="secondary"
        disabled={attach.busy}
        aria-busy={attach.busy || undefined}
        onClick={() => (offer === null ? dispatch('attach') : input.current?.click())}
      >
        {attach.busy ? t('blocks.upload.uploading') : attach.label}
      </Button>
      {failure === null ? null : (
        <p role="alert" data-testid="composer-attach-error" className="m-0 text-danger text-sm">
          {failure}
        </p>
      )}
      {done === null ? null : (
        <p role="status" data-testid="composer-attach-done" className="m-0 text-muted-fg text-sm">
          {done}
        </p>
      )}
    </div>
  );
}

function Form({ model, dispatch }: { readonly model: Shown; readonly dispatch: Dispatch }): ReactNode {
  const form = useFocusOnExpand(model.expanded);
  if (model.type === null) {
    return null;
  }
  if (!model.expanded) {
    return (
      <Input
        testId="composer-placeholder"
        aria-label={model.label}
        readOnly
        placeholder={model.placeholder}
        onFocus={() => dispatch('expand')}
      />
    );
  }
  return (
    <form
      ref={form}
      className="flex flex-col gap-2"
      onSubmit={(event) => {
        event.preventDefault();
        if (model.canSubmit) dispatch('submit');
      }}
    >
      {model.types.length < 2 ? null : (
        <div className="flex gap-1">
          {model.types.map((type) => (
            <Button
              key={type.value}
              type="button"
              size="sm"
              testId={`composer-type-${type.value}`}
              variant={type.value === model.type ? 'primary' : 'secondary'}
              aria-pressed={type.value === model.type}
              onClick={() => dispatch('setType', { type: type.value })}
            >
              {type.label}
            </Button>
          ))}
        </div>
      )}
      {model.fields.map((control) => (
        <CoreFieldControl
          key={`${model.type}:${control.field}`}
          control={control as unknown as RenderModelRecordFormControl}
          dispatch={dispatch}
        />
      ))}
      {model.failure === null ? null : (
        <p role="alert" data-testid="composer-failure" className="m-0 text-danger text-sm">
          {model.failure}
        </p>
      )}
      <div className="flex gap-2">
        <Button
          type="submit"
          testId="composer-submit"
          size="sm"
          disabled={!model.canSubmit}
          aria-busy={model.busy || undefined}
        >
          {model.submitLabel}
        </Button>
        <Button type="button" testId="composer-cancel" size="sm" variant="secondary" onClick={() => dispatch('cancel')}>
          {model.cancelLabel}
        </Button>
      </div>
    </form>
  );
}

/** `kn.record-composer` in a view. */
export function RecordComposerNode({ model, dispatch }: ViewComponentProps<RenderModelRecordComposer>): ReactNode {
  if (model === undefined || !model.shown) {
    return null;
  }
  return (
    <section data-testid="record-composer" aria-label={model.label} className="flex flex-col gap-2">
      <Form model={model} dispatch={dispatch} />
      {model.attach === null ? null : <Attach attach={model.attach} dispatch={dispatch} />}
    </section>
  );
}
