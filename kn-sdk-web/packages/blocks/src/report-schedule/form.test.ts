import { describe, expect, it } from 'vitest';
import { PAGE, RESULT, scheduleOf } from '../testing/reportSchedule.ts';
import { conditionOf, type Form, formOf, missingOf, newForm, shifted, toggled, writtenOf } from './form.ts';
import { judged } from './SendPart.tsx';
import { addressed, chosen } from './values.ts';
import { isAllowed } from './WhoPart.tsx';

const form = (change: Partial<Form> = {}): Form => ({ ...newForm('usr_1', 'Europe/Oslo', {}), ...change });
const only = { dataset: 'orders', is: 'above', of: 'total', value: 'amount', amount: '5', repeat: null } as const;

describe('the schedule form', () => {
  it('begins weekly on Monday at 8:00, in their zone, to them, by mail and inbox (R27)', () => {
    expect(writtenOf(form())).toEqual({
      name: null,
      cron: '0 8 * * 1',
      timeZone: 'Europe/Oslo',
      calendar: null,
      onNonWorkingDay: 'run',
      parameters: {},
      condition: null,
      channels: ['email', 'in-app'],
      attach: [],
      summary: true,
      data: 'own',
      recipients: [{ kind: 'user', id: 'usr_1' }],
    });
  });

  it('confirms a copy, and nothing else', () => {
    expect(writtenOf(form({ data: 'copy' })).confirmed).toBe(true);
    expect('confirmed' in writtenOf(form())).toBe(false);
  });

  it('reads a stored schedule back as it is', () => {
    const condition = {
      dataset: 'orders',
      value: 'amount',
      of: 'total',
      is: 'risesBy',
      amount: '0.125',
      repeat: 'always',
    };
    const stored = scheduleOf({ condition: condition as never, name: 'Weekly', data: 'copy' });
    const read = formOf(stored);
    expect(read.only?.amount).toBe('12.5');
    expect(writtenOf(read)).toMatchObject({ name: 'Weekly', cron: '0 8 * * 1', condition, data: 'copy' });
  });

  it('moves the point of a percentage exactly', () => {
    expect(shifted('0.1', 2)).toBe('10');
    expect(shifted('12.5', -2)).toBe('0.125');
    expect(shifted('7', -2)).toBe('0.07');
    expect(shifted('-3', -2)).toBe('-0.03');
  });

  it('tells again only after a change when it runs many times a day (R7)', () => {
    expect(conditionOf(form({ only }))?.repeat).toBe('always');
    expect(conditionOf({ only, when: { every: 'other', cron: '0 * * * *' } })?.repeat).toBe('onChange');
    expect(conditionOf(form({ only: { ...only, is: 'notEmpty' } }))).toEqual({
      dataset: 'orders',
      is: 'notEmpty',
      repeat: 'always',
    });
  });

  it('names what is missing', () => {
    expect(missingOf(form())).toEqual([]);
    expect(missingOf(form({ recipients: [], channels: [], only: { ...only, amount: 'much' } }))).toEqual([
      'amount',
      'recipients',
      'channels',
    ]);
  });

  it('sends no files without mail', () => {
    const attach = toggled([], 'pdf', true, undefined);
    expect(writtenOf(form({ attach })).attach).toEqual([{ format: 'pdf' }]);
    expect(writtenOf(form({ attach, channels: ['in-app'] })).attach).toEqual([]);
    expect(toggled(attach, 'csv', true, 'orders')).toEqual([{ format: 'pdf' }, { format: 'csv', dataset: 'orders' }]);
  });
});

describe('what a condition may look at (R6)', () => {
  it('is a figure of a table, or whether there is anything', () => {
    expect(judged(PAGE, RESULT)).toEqual([
      {
        key: 'orders',
        title: 'Orders',
        values: [{ key: 'amount', label: 'Amount' }],
        is: ['above', 'below', 'risesBy', 'fallsBy', 'notEmpty'],
        of: ['total', 'anyGroup'],
      },
    ]);
    expect(judged(PAGE, null)[0]?.is).toEqual(['notEmpty']);
  });
});

describe('the values a schedule takes from the report', () => {
  const [period, region] = PAGE.parameters;
  it('are the ones in its address, as the server takes them', () => {
    expect(addressed(period as never, 'last-month')).toEqual({ preset: 'last-month' });
    expect(chosen(PAGE.parameters, (name) => (name === 'p.region' ? 'north' : null))).toEqual({ region: 'north' });
    expect(addressed(region as never, 'north')).toBe('north');
  });
});

describe('an outside address (R25)', () => {
  it('must be at a listed domain, its own and no other', () => {
    expect(isAllowed(' ann@Partner.example ', ['partner.example'])).toBe(true);
    expect(isAllowed('ann@sub.partner.example', ['partner.example'])).toBe(false);
    expect(isAllowed('partner.example', ['partner.example'])).toBe(false);
  });
});
