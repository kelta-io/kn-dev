/**
 * Add countries (kn-dev spec p8/14 R28): a picklist editor's button that fills its values from
 * kn-protocol `ui/countries.json` (a symlink, read on the first click as a chunk of its own):
 * `{value: <CODE>, label: <name>, icon: flag:<code>}` per country, merged by value with the values
 * already there, which keep their place, label and icon. It is ordinary metadata the user saves;
 * nothing is seeded.
 */
import { Button, useT } from '@kn/ui';
import { type ReactNode, useState } from 'react';

export interface Country {
  /** ISO 3166-1 alpha-2, upper case. */
  readonly code: string;
  /** The English name (CLDR). */
  readonly name: string;
}

/** A picklist value as the merge sees it: its other members are kept as they are. */
export interface PicklistValueLike {
  readonly value: string;
  readonly label?: string | undefined;
  readonly icon?: string | undefined;
}

/** A country's picklist value. */
export interface CountryValue {
  readonly value: string;
  readonly label: string;
  readonly icon: string;
}

let countries: Promise<readonly Country[]> | undefined;

/** The country list, read once per page. */
export function loadCountries(): Promise<readonly Country[]> {
  countries ??= import('./countries.json').then((module) => module.default.countries as readonly Country[]);
  return countries;
}

/** The picklist value of a country. */
export const countryValue = (country: Country): CountryValue => ({
  value: country.code,
  label: country.name,
  icon: `flag:${country.code.toLowerCase()}`,
});

/**
 * `values` with every country of `list` whose code is not a value yet appended in the list's order;
 * the values already there are kept as they are, in their order.
 */
export function withCountries<T extends PicklistValueLike>(
  values: readonly T[],
  list: readonly Country[],
): (T | CountryValue)[] {
  const taken = new Set(values.map((option) => option.value));
  return [...values, ...list.filter((country) => !taken.has(country.code)).map(countryValue)];
}

export interface AddCountriesButtonProps<T extends PicklistValueLike> {
  readonly values: readonly T[];
  readonly onChange: (values: (T | CountryValue)[]) => void;
  readonly disabled?: boolean | undefined;
  readonly testId?: string | undefined;
}

export function AddCountriesButton<T extends PicklistValueLike>({
  values,
  onChange,
  disabled = false,
  testId = 'picklist-add-countries',
}: AddCountriesButtonProps<T>): ReactNode {
  const t = useT();
  const [state, setState] = useState<'idle' | 'loading' | 'failed'>('idle');
  const add = async (): Promise<void> => {
    setState('loading');
    try {
      const list = await loadCountries();
      onChange(withCountries(values, list));
      setState('idle');
    } catch {
      countries = undefined;
      setState('failed');
    }
  };
  return (
    <div className="flex flex-col gap-1">
      <Button
        type="button"
        variant="secondary"
        testId={testId}
        disabled={disabled || state === 'loading'}
        aria-busy={state === 'loading' || undefined}
        onClick={() => void add()}
      >
        {t('blocks.picklist.addCountries')}
      </Button>
      {state === 'failed' ? (
        <p role="alert" className="text-danger text-xs">
          {t('blocks.picklist.countriesFailed')}
        </p>
      ) : null}
    </div>
  );
}
