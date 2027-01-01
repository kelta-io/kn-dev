import { Field, Input } from '@kn/ui';
import { type ReactNode, useState } from 'react';

interface WholeNumberProps {
  readonly id: string;
  readonly label: string;
  readonly value: number | undefined;
  readonly least: number;
  readonly most: number;
  readonly testId?: string;
  readonly onChange: (value: number) => void;
}

/** A number typed freely: what does not fit yet, such as a minus sign alone, is not written. */
export function WholeNumber({ id, label, value, least, most, testId, onChange }: WholeNumberProps): ReactNode {
  const [typed, setTyped] = useState<string | null>(null);
  return (
    <Field id={id} label={label}>
      {(aria) => (
        <Input
          {...aria}
          type="number"
          step={1}
          min={least}
          max={most}
          {...(testId === undefined ? {} : { testId })}
          value={typed ?? value ?? ''}
          onChange={(event) => {
            setTyped(event.target.value);
            const next = Number(event.target.value);
            if (event.target.value !== '' && Number.isInteger(next) && next >= least && next <= most) onChange(next);
          }}
          onBlur={() => setTyped(null)}
        />
      )}
    </Field>
  );
}
