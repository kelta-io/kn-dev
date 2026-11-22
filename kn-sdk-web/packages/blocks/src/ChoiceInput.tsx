import { Field, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import { useStateEntry } from './view-runtime/statePort.ts';

export interface ChoiceOption {
  /** What the input writes to the state entry. */
  readonly value: string;
  readonly label: string;
}

export interface ChoiceInputProps {
  /** The view state entry the chosen value is written to: a string entry the view declares. */
  readonly state: string;
  /** The accessible name and visible label. */
  readonly label: string;
  readonly options: readonly ChoiceOption[];
  /** Marks the field required, in text; the action that reads it decides what empty means. */
  readonly required?: boolean;
  readonly testId?: string;
}

/**
 * A labelled native select that writes the chosen option's `value` to one view state entry
 * (kn-dev spec p6/06 C17). Its first option is "no choice": choosing it clears the entry.
 */
export function ChoiceInput({
  state,
  label,
  options,
  required = false,
  testId = 'choice-input',
}: ChoiceInputProps): ReactNode {
  const t = useT();
  const id = useId();
  const entry = useStateEntry(state);
  const value = entry.value ?? '';
  return (
    <Field id={id} label={label} required={required} testId={testId}>
      {(aria) => (
        <NativeSelect
          {...aria}
          testId={`${testId}-control`}
          value={value}
          onChange={(event) => entry.write(event.target.value === '' ? null : event.target.value)}
        >
          <option value="">{t('blocks.choiceInput.none')}</option>
          {options.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
}
