/**
 * A value format's controls (kn-dev spec p8/14 R18, R27): its kind and the members the kind takes.
 * `FieldDisplayEditor` edits a field's own format with them, the field binder one placement's
 * (p8/40 R22).
 */
import { Checkbox, Field, Label, NativeSelect, useT } from '@kn/ui';
import { type ReactNode, useMemo } from 'react';
import type { ValueFormat, ValueKind } from '../format/value.ts';
import units from '../units.json' with { type: 'json' };
import {
  CURRENCY_DISPLAYS,
  DURATION_UNITS,
  dateFormsFor,
  type FormatMember,
  membersFor,
  NOTATIONS,
  SCALES,
  SIGN_DISPLAYS,
  UNIT_DISPLAYS,
  withKind,
  withMember,
} from './model.ts';

const DIGITS = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10] as const;

/** ISO 4217 codes the runtime knows, each with its name in `locale`. */
function currencies(locale: string): readonly { readonly code: string; readonly name: string }[] {
  const codes = typeof Intl.supportedValuesOf === 'function' ? Intl.supportedValuesOf('currency') : [];
  let names: Intl.DisplayNames | undefined;
  try {
    names = new Intl.DisplayNames([locale], { type: 'currency' });
  } catch {
    names = undefined;
  }
  return codes.map((code) => ({ code, name: names?.of(code) ?? code }));
}

/** A simple unit's long name in `locale` (`kilograms`), else its id. */
function unitName(unit: string, locale: string): string {
  try {
    const parts = new Intl.NumberFormat(locale, { style: 'unit', unit, unitDisplay: 'long' }).formatToParts(2);
    const name = parts
      .filter((part) => part.type === 'unit')
      .map((part) => part.value)
      .join('');
    return name === '' ? unit : name;
  } catch {
    return unit;
  }
}

export interface FormatControlsProps {
  readonly id: string;
  readonly testId: string;
  readonly kinds: readonly ValueKind[];
  /** The field is a MONEY: its currency is the value's. */
  readonly money: boolean;
  readonly format: ValueFormat | undefined;
  readonly locale: string;
  readonly disabled: boolean;
  readonly problem: string | null;
  /** What no format of its own is called; default the type's built-in one. */
  readonly blank?: string | undefined;
  /** Members not offered: paper has no `age` (kn-dev spec p8/45 R16). */
  readonly omit?: readonly FormatMember[] | undefined;
  readonly onChange: (format: ValueFormat | undefined) => void;
}

/** The format's kind and the members it takes. */
export function FormatControls({
  id,
  testId,
  kinds,
  money,
  format,
  locale,
  disabled,
  problem,
  blank,
  omit,
  onChange,
}: FormatControlsProps): ReactNode {
  const t = useT();
  const codes = useMemo(() => (format?.kind === 'currency' ? currencies(locale) : []), [format?.kind, locale]);
  const simpleUnits = useMemo(
    () => (format?.kind === 'unit' ? units.units.map((unit) => ({ unit, name: unitName(unit, locale) })) : []),
    [format?.kind, locale],
  );
  // A MONEY value shows in its own currency: a `currency` member would be a formatMismatch (spec p10/03 R34).
  const members = (format === undefined ? [] : membersFor(format)).filter(
    (member) => !(money && member === 'currency') && omit?.includes(member) !== true,
  );
  const set = (member: FormatMember, value: unknown): void => {
    if (format !== undefined) onChange(withMember(format, member, value));
  };
  const choice = (
    member: FormatMember,
    label: string,
    options: readonly { readonly value: string; readonly label: string }[],
    blank: string,
    read: (text: string) => unknown = (text) => text,
  ): ReactNode => (
    <Field
      key={member}
      id={`${id}-${member}`}
      label={label}
      {...(problem === `/${member}` ? { error: t('blocks.fieldDisplay.problem') } : {})}
    >
      {(aria) => (
        <NativeSelect
          {...aria}
          testId={`${testId}-${member}`}
          disabled={disabled}
          value={format?.[member] === undefined ? '' : String(format[member])}
          onChange={(event) => set(member, event.target.value === '' ? undefined : read(event.target.value))}
        >
          <option value="">{blank}</option>
          {options.map((option) => (
            <option key={option.value} value={option.value}>
              {option.label}
            </option>
          ))}
        </NativeSelect>
      )}
    </Field>
  );
  const check = (member: 'grouping' | 'accounting' | 'time' | 'age', label: string, on: boolean): ReactNode => (
    <div key={member} className="flex items-center gap-2">
      <Checkbox
        id={`${id}-${member}`}
        testId={`${testId}-${member}`}
        checked={on}
        disabled={disabled}
        onCheckedChange={(checked) => {
          const value = checked === true;
          // Each member's default is left out: grouping and age default on, accounting and time off.
          set(
            member,
            member === 'accounting' || member === 'time' ? (value ? true : undefined) : value ? undefined : false,
          );
        }}
      />
      <Label htmlFor={`${id}-${member}`}>{label}</Label>
    </div>
  );
  const listed = (values: readonly string[], prefix: string) =>
    values.map((value) => ({ value, label: t(`${prefix}.${value}`) }));
  const digitOptions = (most: number) =>
    DIGITS.filter((digit) => digit <= most).map((digit) => ({ value: String(digit), label: String(digit) }));

  const control = (member: FormatMember): ReactNode => {
    if (format === undefined) return null;
    switch (member) {
      case 'currency':
        return choice(
          member,
          t('blocks.fieldDisplay.currency'),
          codes.map(({ code, name }) => ({ value: code, label: `${code} · ${name}` })),
          t('blocks.fieldDisplay.currencyFromRecord'),
        );
      case 'unit':
        return format.kind === 'duration'
          ? choice(
              member,
              t('blocks.fieldDisplay.durationUnit'),
              listed(DURATION_UNITS, 'blocks.fieldDisplay.duration'),
              t('blocks.fieldDisplay.durationDefault'),
            )
          : choice(
              member,
              t('blocks.fieldDisplay.unit'),
              simpleUnits.map(({ unit, name }) => ({ value: unit, label: name })),
              t('blocks.fieldDisplay.chooseUnit'),
            );
      case 'digits':
        return choice(
          member,
          t('blocks.fieldDisplay.digits'),
          digitOptions(10),
          t('blocks.fieldDisplay.default'),
          Number,
        );
      case 'minDigits':
        return choice(
          member,
          t('blocks.fieldDisplay.minDigits'),
          digitOptions(format.digits ?? 10),
          t('blocks.fieldDisplay.default'),
          Number,
        );
      case 'notation':
        return choice(
          member,
          t('blocks.fieldDisplay.notation'),
          listed(NOTATIONS, 'blocks.fieldDisplay.notationValue'),
          t('blocks.fieldDisplay.default'),
        );
      case 'signDisplay':
        return choice(
          member,
          t('blocks.fieldDisplay.signDisplay'),
          listed(SIGN_DISPLAYS, 'blocks.fieldDisplay.sign'),
          t('blocks.fieldDisplay.default'),
        );
      case 'currencyDisplay':
        return choice(
          member,
          t('blocks.fieldDisplay.currencyDisplay'),
          listed(CURRENCY_DISPLAYS, 'blocks.fieldDisplay.currencyShows'),
          t('blocks.fieldDisplay.default'),
        );
      case 'scale':
        return choice(
          member,
          t('blocks.fieldDisplay.scale'),
          listed(SCALES, 'blocks.fieldDisplay.scaleValue'),
          t('blocks.fieldDisplay.default'),
        );
      case 'unitDisplay':
        return choice(
          member,
          t('blocks.fieldDisplay.unitDisplay'),
          listed(UNIT_DISPLAYS, 'blocks.fieldDisplay.unitShows'),
          t('blocks.fieldDisplay.default'),
        );
      case 'dateForm':
        return choice(
          member,
          t('blocks.fieldDisplay.dateForm'),
          listed(dateFormsFor(format.kind), 'blocks.fieldDisplay.form'),
          t('blocks.fieldDisplay.default'),
        );
      case 'grouping':
        return check(member, t('blocks.fieldDisplay.grouping'), format.grouping !== false);
      case 'accounting':
        return check(member, t('blocks.fieldDisplay.accounting'), format.accounting === true);
      case 'time':
        return check(member, t('blocks.fieldDisplay.time'), format.time === true);
      case 'age':
        return check(member, t('blocks.fieldDisplay.age'), format.age !== false);
      default:
        return null;
    }
  };

  return (
    <fieldset data-testid={`${testId}-format`} className="m-0 flex flex-col gap-2 border-0 p-0">
      <legend className="sr-only">{t('blocks.fieldDisplay.format')}</legend>
      <Field id={`${id}-kind`} label={t('blocks.fieldDisplay.format')}>
        {(aria) => (
          <NativeSelect
            {...aria}
            testId={`${testId}-kind`}
            disabled={disabled}
            value={format?.kind ?? ''}
            onChange={(event) => {
              const kind = kinds.find((candidate) => candidate === event.target.value);
              onChange(kind === undefined ? undefined : withKind(format, kind));
            }}
          >
            <option value="">{blank ?? t('blocks.fieldDisplay.builtIn')}</option>
            {kinds.map((kind) => (
              <option key={kind} value={kind}>
                {t(`blocks.fieldDisplay.kind.${kind}`)}
              </option>
            ))}
          </NativeSelect>
        )}
      </Field>
      {members.length === 0 ? null : (
        <div className="grid grid-cols-1 gap-2 sm:grid-cols-2">{members.map((member) => control(member))}</div>
      )}
    </fieldset>
  );
}
