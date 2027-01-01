// The schedule form's state and what it sends (kn-dev spec p11/06 R27).
import { cronOf, manyADay, START, type When, whenOf } from './cron.ts';
import type { Tested, Times, Written } from './port.ts';
import type { Attached, Attributes, Channel, Condition, Format, Named, Recipient, Schedule } from './types.ts';

/** "Only when": the amount as the person writes it, a percentage for a rise or a fall. */
export interface Only {
  readonly dataset: string;
  readonly is: Condition['is'];
  readonly of: 'total' | 'anyGroup';
  readonly value: string;
  readonly amount: string;
  /** `null` until they choose: the default follows how often it runs (R7). */
  readonly repeat: 'always' | 'onChange' | null;
}

export interface Form {
  readonly name: string;
  readonly when: When;
  readonly timeZone: string;
  readonly calendar: string | null;
  readonly onNonWorkingDay: Attributes['onNonWorkingDay'];
  readonly parameters: Attributes['parameters'];
  readonly only: Only | null;
  readonly channels: readonly Channel[];
  readonly attach: readonly Attached[];
  readonly summary: boolean;
  readonly data: Attributes['data'];
  readonly recipients: readonly Named[];
}

/** Weekly, Monday 8:00, their own zone, to them alone, by mail and inbox (R27). */
export const newForm = (me: string | null, timeZone: string, parameters: Attributes['parameters']): Form => ({
  name: '',
  when: START,
  timeZone,
  calendar: null,
  onNonWorkingDay: 'run',
  parameters,
  only: null,
  channels: ['email', 'in-app'],
  attach: [],
  summary: true,
  data: 'own',
  recipients: me === null ? [] : [{ kind: 'user', id: me, name: null }],
});

const DECIMAL = /^(-?)(\d+)(?:\.(\d+))?$/;

/** A decimal with its point moved, exactly: `0.125` by 2 is `12.5`. */
export function shifted(text: string, places: number): string {
  const [, sign = '', whole = '', part = ''] = DECIMAL.exec(text.trim()) ?? [];
  if (whole === '') return text;
  const digits = `${'0'.repeat(Math.max(0, -places))}${whole}${part}${'0'.repeat(Math.max(0, places))}`;
  const point = digits.length - part.length - Math.max(0, places) + places;
  const before = digits.slice(0, point).replace(/^0+(?=\d)/, '') || '0';
  const after = digits.slice(point).replace(/0+$/, '');
  return `${sign}${before}${after === '' ? '' : `.${after}`}`;
}

export const isShare = (is: Condition['is']): boolean => is === 'risesBy' || is === 'fallsBy';
export const isAmount = (text: string): boolean => DECIMAL.test(text.trim());

export function formOf({ attributes }: Schedule): Form {
  const { condition } = attributes;
  return {
    name: attributes.name ?? '',
    when: whenOf(attributes.cron),
    timeZone: attributes.timeZone,
    calendar: attributes.calendar,
    onNonWorkingDay: attributes.onNonWorkingDay,
    parameters: attributes.parameters,
    only:
      condition === null
        ? null
        : {
            dataset: condition.dataset,
            is: condition.is,
            of: condition.of ?? 'total',
            value: condition.value ?? '',
            amount: isShare(condition.is) ? shifted(condition.amount ?? '', 2) : (condition.amount ?? ''),
            repeat: condition.repeat ?? null,
          },
    channels: attributes.channels,
    attach: attributes.attach,
    summary: attributes.summary,
    data: attributes.data,
    recipients: attributes.recipients,
  };
}

/** A recipient as a write names them. */
export function recipientOf(named: Named): Recipient {
  switch (named.kind) {
    case 'user':
    case 'profile':
      return { kind: named.kind, id: named.id };
    case 'node':
      return { kind: 'node', id: named.id, includeBelow: named.includeBelow === true };
    case 'address':
      return { kind: 'address', address: named.address };
    case 'chat':
      return { kind: 'chat', target: named.target };
  }
}

/** One recipient told from another. */
export const keyOf = (one: Recipient | Named): string =>
  `${one.kind}:${one.kind === 'address' ? one.address.toLowerCase() : one.kind === 'chat' ? one.target : one.id}`;

export function conditionOf({ only, when }: Pick<Form, 'only' | 'when'>): Condition | null {
  if (only === null) return null;
  const repeat = only.repeat ?? (manyADay(cronOf(when)) ? 'onChange' : 'always');
  return only.is === 'notEmpty'
    ? { dataset: only.dataset, is: 'notEmpty', repeat }
    : {
        dataset: only.dataset,
        value: only.value,
        of: only.of,
        is: only.is,
        amount: isShare(only.is) ? shifted(only.amount, -2) : only.amount.trim(),
        repeat,
      };
}

export const timesOf = (form: Form): Times => ({
  cron: cronOf(form.when),
  timeZone: form.timeZone,
  calendar: form.calendar,
  onNonWorkingDay: form.calendar === null ? 'run' : form.onNonWorkingDay,
  data: form.data,
  recipients: form.recipients.map(recipientOf),
});

export const testedOf = (form: Form): Tested => ({
  timeZone: form.timeZone,
  parameters: form.parameters,
  condition: conditionOf(form),
  channels: [...form.channels],
  // Files go with the mail.
  attach: form.channels.includes('email') ? [...form.attach] : [],
  summary: form.summary,
});

export const writtenOf = (form: Form): Written => ({
  name: form.name.trim() === '' ? null : form.name.trim(),
  ...timesOf(form),
  ...testedOf(form),
  ...(form.data === 'copy' ? { confirmed: true as const } : {}),
});

/** What is missing, by the part of the form that says so. */
export type Missing = 'weekdays' | 'recipients' | 'channels' | 'amount';

export function missingOf(form: Form): readonly Missing[] {
  const missing: Missing[] = [];
  if (form.when.every === 'week' && form.when.weekdays.length === 0) missing.push('weekdays');
  if (form.only !== null && form.only.is !== 'notEmpty' && !isAmount(form.only.amount)) missing.push('amount');
  if (form.recipients.length === 0) missing.push('recipients');
  if (form.channels.length === 0) missing.push('channels');
  return missing;
}

/** `attach` with one file more, or without it. */
export function toggled(
  attach: readonly Attached[],
  format: Format,
  on: boolean,
  dataset: string | undefined,
): readonly Attached[] {
  const rest = attach.filter((one) => one.format !== format);
  if (!on) return rest;
  return [...rest, format === 'csv' && dataset !== undefined ? { format, dataset } : { format }];
}
