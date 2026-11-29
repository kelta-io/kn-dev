import type { RenderModelTextInput } from '@kn/protocol';
import { Field, Input, Textarea } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

export interface TextInputProps {
  /** The view state entry the text is written to: a string entry the view declares. */
  readonly state: string;
  /** The accessible name and visible label. */
  readonly label: string;
  /** A text area instead of a one-line input. */
  readonly multiline?: boolean;
  /** The text area's visible lines. */
  readonly rows?: number;
  /** At most this many characters; the model's `maxLength` also counts the state entry's own limit. */
  readonly maxLength?: number;
  /** Marks the field required, in text; the action that reads it decides what empty means. */
  readonly required?: boolean;
  readonly placeholder?: string;
}

/**
 * `kn.text-input` (kn-dev spec p6/06 C17, p2/46 R25): a labelled text input or text area that
 * shows its state entry's value from the core's model and sends each edit as `change {value}`.
 * The core writes the entry, so a `setState` clears it; the block keeps no value of its own.
 */
export function TextInputNode({ testId, props, model, dispatch }: ViewComponentProps<RenderModelTextInput>): ReactNode {
  const id = useId();
  const { label, multiline = false, rows = 4, required = false, placeholder } = props as unknown as TextInputProps;
  const fieldId = `${testId}-field`;
  // The core's limit: the smaller of the prop and the state entry schema's.
  const maxLength = model?.maxLength;
  const common = {
    value: model?.value ?? '',
    ...(maxLength === undefined ? {} : { maxLength }),
    ...(placeholder === undefined ? {} : { placeholder }),
    testId: `${fieldId}-control`,
  };
  const change = (value: string) => dispatch('change', { value });
  return (
    <Field id={id} label={label} required={required} testId={fieldId}>
      {(aria) =>
        multiline ? (
          <Textarea {...aria} {...common} rows={rows} onChange={(event) => change(event.target.value)} />
        ) : (
          <Input {...aria} {...common} type="text" onChange={(event) => change(event.target.value)} />
        )
      }
    </Field>
  );
}

/** The descriptor's `codeExport` name (`@kn/blocks` `TextInput`): the view path is the only one. */
export { TextInputNode as TextInput };
