import { type FieldAria, Input, NativeSelect, useT } from '@kn/ui';
import type { ReactNode } from 'react';
import { AMOUNT, type ControlParts, type ControlValue, CURRENCY, type CurrencyRow, fractionDigits } from './fields.ts';

export interface MoneyInputsProps {
  readonly aria: FieldAria;
  /** The field's name: the amount's test id is `field-<name>`, the currency's `field-<name>-currency`. */
  readonly name: string;
  readonly parts: ControlParts;
  /** The fixed currency's code: shown, not editable (spec p10/03 R33). */
  readonly fixed: string | null;
  /** What the picker offers (a fixed field: its one row), with each currency's exponent. */
  readonly choices: readonly CurrencyRow[];
  readonly disabled: boolean;
  readonly onChange: (value: ControlValue) => void;
  readonly onBlur?: (() => void) | undefined;
  /** Wraps the amount input (the core's affix). */
  readonly wrap?: ((input: ReactNode) => ReactNode) | undefined;
}

/**
 * A money control (spec p10/03 R33): an amount input whose digits come from the currency's
 * exponent, and the currency (a variable field's picker, a fixed field's code), bound to the one
 * `{amount, currency}` object. Digits beyond the exponent are refused as the user types.
 */
export function MoneyInputs({
  aria,
  name,
  parts,
  fixed,
  choices,
  disabled,
  onChange,
  onBlur,
  wrap,
}: MoneyInputsProps): ReactNode {
  const t = useT();
  const code = fixed ?? (parts[CURRENCY] ?? '').trim();
  const exponent = choices.find((row) => row.code === code)?.exponent;
  const step = exponent === undefined ? undefined : exponent === 0 ? '1' : `0.${'0'.repeat(exponent - 1)}1`;
  const amountLabel = `${aria.id}-${AMOUNT}-label`;
  const currencyLabel = `${aria.id}-${CURRENCY}-label`;
  const input = (
    <Input
      {...aria}
      aria-labelledby={`${aria.id}-label ${amountLabel}`}
      testId={`field-${name}`}
      type="text"
      inputMode="decimal"
      data-step={step}
      data-digits={exponent}
      value={parts[AMOUNT] ?? ''}
      onChange={(event) => {
        const typed = event.target.value;
        // A digit beyond the exponent is refused as typed, never rounded.
        if (exponent !== undefined && (fractionDigits(typed) > exponent || (exponent === 0 && typed.includes('.')))) {
          return;
        }
        onChange({ ...parts, [AMOUNT]: typed, ...(fixed === null ? {} : { [CURRENCY]: fixed }) });
      }}
      disabled={disabled}
    />
  );
  return (
    <fieldset
      aria-labelledby={`${aria.id}-label`}
      onBlur={(event) => {
        if (!event.currentTarget.contains(event.relatedTarget as Node | null)) {
          onBlur?.();
        }
      }}
      className="m-0 flex min-w-0 items-end gap-2 border-0 p-0"
    >
      <div className="flex min-w-0 flex-1 flex-col gap-1">
        <span id={amountLabel} className="text-muted-fg text-xs">
          {t('blocks.currency.amount')}
        </span>
        {wrap === undefined ? input : wrap(input)}
      </div>
      <div className="flex w-28 flex-col gap-1">
        <span id={currencyLabel} className="text-muted-fg text-xs">
          {t('blocks.currency.code')}
        </span>
        {fixed === null ? (
          <NativeSelect
            id={`${aria.id}-${CURRENCY}`}
            aria-labelledby={`${aria.id}-label ${currencyLabel}`}
            data-testid={`field-${name}-currency`}
            className="h-8 w-full rounded border border-input bg-background px-2 text-sm"
            value={code}
            disabled={disabled}
            onChange={(event) => onChange({ ...parts, [CURRENCY]: event.target.value })}
          >
            <option value="" />
            {choices.map((row) => (
              <option key={row.code} value={row.code}>
                {row.code}
              </option>
            ))}
            {code !== '' && !choices.some((row) => row.code === code) ? (
              <option value={code} disabled>
                {code}
              </option>
            ) : null}
          </NativeSelect>
        ) : (
          <span data-testid={`field-${name}-currency`} className="flex h-8 items-center text-sm">
            {fixed}
          </span>
        )}
      </div>
    </fieldset>
  );
}
