import { Field, Input, Textarea } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { useStateEntry } from './view-runtime/statePort.ts';

export interface TextInputProps {
  /** The view state entry the text is written to: a string entry the view declares. */
  readonly state: string;
  /** The accessible name and visible label. */
  readonly label: string;
  /** A text area instead of a one-line input. */
  readonly multiline?: boolean;
  /** The text area's visible lines. */
  readonly rows?: number;
  /** At most this many characters; the state entry's own `maxLength` caps it too. */
  readonly maxLength?: number;
  /** Marks the field required, in text; the action that reads it decides what empty means. */
  readonly required?: boolean;
  readonly placeholder?: string;
  readonly testId?: string;
}

/**
 * A labelled text input or text area that writes one view state entry (kn-dev spec p6/06 C17):
 * each edit sets the entry, and the entry is what it shows, so a `setState` clears it.
 */
export function TextInput({
  state,
  label,
  multiline = false,
  rows = 4,
  maxLength,
  required = false,
  placeholder,
  testId = 'text-input',
}: TextInputProps): ReactNode {
  const id = useId();
  const entry = useStateEntry(state);
  const limits = [maxLength, entry.maxLength].filter((limit) => limit !== undefined);
  const limit = limits.length === 0 ? undefined : Math.min(...limits);
  const common = {
    value: entry.value ?? '',
    ...(limit === undefined ? {} : { maxLength: limit }),
    ...(placeholder === undefined ? {} : { placeholder }),
    testId: `${testId}-control`,
  };
  return (
    <Field id={id} label={label} required={required} testId={testId}>
      {(aria) =>
        multiline ? (
          <Textarea {...aria} {...common} rows={rows} onChange={(event) => entry.write(event.target.value)} />
        ) : (
          <Input {...aria} {...common} type="text" onChange={(event) => entry.write(event.target.value)} />
        )
      }
    </Field>
  );
}
