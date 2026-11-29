import type { RenderModelUploadButton } from '@kn/protocol';
import { Button, useT } from '@kn/ui';
import { createContext, type ReactNode, useContext, useRef } from 'react';
import type { ViewComponentProps } from '../view-runtime/registry.tsx';

export interface UploadButtonProps {
  readonly module: string;
  /** The route that creates the file's row and answers `meta.upload` (a `POST`). */
  readonly route: string;
  /** The route that completes it (a `POST`, its one `*` the created id). */
  readonly complete: string;
  /** The JSON:API `data.type` of the create. */
  readonly type: string;
  readonly label: string;
  /** More attributes of the create, such as the record the file belongs to. */
  readonly attributes?: Readonly<Record<string, string | number | boolean | null>> | undefined;
  /** The file chooser's `accept` list. */
  readonly accept?: string | undefined;
}

/**
 * Where the block's own file chooser hands the files the user chose, so the host's `pickFiles`
 * answers the core's `files.pick` with them. Absent, a click only sends `pick` and the host opens
 * its own chooser.
 */
export const UploadPickContext = createContext<((files: readonly File[]) => void) | null>(null);

/**
 * `kn.upload-button` in a view (kn-dev spec p4/16 G7, p2/46 R25): the core runs the upload (the
 * pick, the create with the host's hash, the presigned `upload`, the completion, the reread);
 * this draws `render-models/kn.upload-button.v1` and sends `pick`. The browser's chooser is the
 * block's hidden input: what the user chose goes to the host through `UploadPickContext`.
 */
export function UploadButtonNode({
  testId,
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelUploadButton>): ReactNode {
  const t = useT();
  const offer = useContext(UploadPickContext);
  const input = useRef<HTMLInputElement>(null);
  if (model === undefined || !model.shown) {
    return null;
  }
  const id = `${testId}-upload`;
  const label = typeof props.label === 'string' ? props.label : '';
  const accept = typeof props.accept === 'string' ? props.accept : undefined;
  const failure =
    model.failure === null ? null : (model.failure.text ?? t(model.failure.key ?? 'blocks.upload.failed'));
  const done = model.done === null ? null : (model.done.text ?? t('blocks.upload.done', { name: model.done.name }));
  return (
    <div className="flex flex-col items-start gap-2">
      <input
        ref={input}
        data-testid={`${id}-input`}
        type="file"
        className="sr-only"
        tabIndex={-1}
        aria-hidden
        {...(accept === undefined ? {} : { accept })}
        onChange={(event) => {
          const files = Array.from(event.currentTarget.files ?? []).slice(0, 1);
          event.currentTarget.value = '';
          if (files.length > 0 && offer !== null) {
            offer(files);
            dispatch('pick');
          }
        }}
      />
      <Button
        testId={id}
        disabled={model.busy}
        aria-busy={model.busy}
        onClick={() => (offer === null ? dispatch('pick') : input.current?.click())}
      >
        {model.busy ? t('blocks.upload.uploading') : label}
      </Button>
      {failure === null ? null : (
        <p role="alert" data-testid={`${id}-error`} className="text-danger text-sm">
          {failure}
        </p>
      )}
      {done === null ? null : (
        <p role="status" data-testid={`${id}-done`} className="text-muted-fg text-sm">
          {done}
        </p>
      )}
    </div>
  );
}
