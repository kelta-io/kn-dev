import type { RenderModelRecordInput } from '@kn/protocol';
import { Combobox, type ComboboxOption, Field } from '@kn/ui';
import { type ReactNode, useCallback, useEffect, useId, useRef } from 'react';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface RecordInputProps {
  /** The view state entry the chosen record's id is written to: a string entry the view declares. */
  readonly state: string;
  /** The accessible name and visible label. */
  readonly label: string;
  /** The collection searched, as the signed-in user. */
  readonly collection: string;
  /** The fields a row shows, in order; the search matches the first one. */
  readonly displayFields: readonly string[];
  /** Fixed equality filters every search carries. */
  readonly filters?: Readonly<Record<string, string>>;
  /** Marks the field required, in text; the action that reads it decides what empty means. */
  readonly required?: boolean;
}

interface Waiting {
  readonly resolve: (options: readonly ComboboxOption[]) => void;
}

/**
 * `kn.record-input` (kn-dev spec p6/06 C17, p2/46 R25): a labelled record lookup. The core reads:
 * typing sends `search {text}` and the model's `options` answer it; choosing sends
 * `change {value}` (clearing sends `null`); `selectedLabel` is the chosen record's label. The
 * combobox's own `search` promise is resolved by the next model whose search has settled.
 */
export function RecordInputNode({
  testId,
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelRecordInput>): ReactNode {
  const id = useId();
  const { label, required = false } = props as unknown as RecordInputProps;
  const fieldId = `${testId}-field`;
  const waiting = useRef<Waiting | null>(null);

  const search = useCallback(
    (query: string, signal: AbortSignal): Promise<readonly ComboboxOption[]> =>
      new Promise((resolve) => {
        const entry: Waiting = { resolve };
        waiting.current = entry;
        signal.addEventListener('abort', () => {
          if (waiting.current === entry) waiting.current = null;
          resolve([]);
        });
        dispatch('search', { text: query });
      }),
    [dispatch],
  );

  useEffect(() => {
    const entry = waiting.current;
    if (entry === null || model === undefined || model.status === 'loading' || model.status === 'idle') return;
    waiting.current = null;
    entry.resolve(model.status === 'ready' ? model.options : []);
  }, [model]);

  return (
    <Field id={id} label={label} required={required} testId={fieldId}>
      {(aria) => (
        <Combobox
          {...aria}
          testId={`${fieldId}-control`}
          value={model?.value ?? null}
          selectedLabel={model?.selectedLabel ?? null}
          onChange={(next) => dispatch('change', { value: next })}
          search={search}
          {...(model === undefined ? {} : { placeholder: model.placeholder })}
        />
      )}
    </Field>
  );
}

/** The descriptor's `codeExport` name (`@kn/blocks` `RecordInput`): the view path is the only one. */
export { RecordInputNode as RecordInput };
