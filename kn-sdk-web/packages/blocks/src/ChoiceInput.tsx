import type { RenderModelChoiceInput } from '@kn/protocol';
import { Field, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useId } from 'react';
import type { ViewComponentProps } from './view-runtime/registry.tsx';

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
}

/**
 * `kn.choice-input` (kn-dev spec p6/06 C17, p2/46 R25): a labelled native select that shows its
 * state entry's value from the core's model and sends the chosen option's `value` as
 * `change {value}`. Its first option is "no choice": choosing it sends `null`.
 */
export function ChoiceInputNode({
  testId,
  props,
  model,
  dispatch,
}: ViewComponentProps<RenderModelChoiceInput>): ReactNode {
  const t = useT();
  const id = useId();
  const { label, options, required = false } = props as unknown as ChoiceInputProps;
  const fieldId = `${testId}-field`;
  return (
    <Field id={id} label={label} required={required} testId={fieldId}>
      {(aria) => (
        <NativeSelect
          {...aria}
          testId={`${fieldId}-control`}
          value={model?.value ?? ''}
          onChange={(event) => dispatch('change', { value: event.target.value === '' ? null : event.target.value })}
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

/** The descriptor's `codeExport` name (`@kn/blocks` `ChoiceInput`): the view path is the only one. */
export { ChoiceInputNode as ChoiceInput };
