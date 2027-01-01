/** When it is sent (kn-dev spec p11/06 R27): a few choices, a zone, working days, and its next times. */
import { Button, Combobox, type ComboboxOption, cn, Field, Input, NativeSelect, useLocale } from '@kn/ui';
import { type ReactNode, useState } from 'react';
import { Part, useMoment, useScheduleT } from './context.tsx';
import { type Chosen, cronWords, type Every, LAST_DAY, START, WEEK, type When, weekdayName } from './cron.ts';
import type { Form } from './form.ts';
import type { Calendar } from './port.ts';

const EVERY: readonly Every[] = ['hour', 'day', 'weekday', 'week', 'month', 'quarter'];
const DAYS_OFF = ['run', 'skip', 'next', 'previous'] as const;
const ZONES_SHOWN = 50;

const two = (value: number): string => String(value).padStart(2, '0');

/** The zones whose name holds `text`; `New York` finds `America/New_York`. */
async function zones(text: string): Promise<readonly ComboboxOption[]> {
  const wanted = text.trim().toLowerCase().replaceAll(' ', '_');
  return ['UTC', ...Intl.supportedValuesOf('timeZone').filter((zone) => zone !== 'UTC')]
    .filter((zone) => zone.toLowerCase().includes(wanted))
    .slice(0, ZONES_SHOWN)
    .map((zone) => ({ value: zone, label: zone.replaceAll('_', ' ') }));
}

export function WhenPart({
  form,
  change,
  calendars,
  leastMinutes,
  next,
  nextFailed,
  missing,
}: {
  readonly form: Form;
  readonly change: (part: Partial<Form>) => void;
  readonly calendars: readonly Calendar[];
  readonly leastMinutes: number;
  readonly next: readonly string[] | undefined;
  /** Why there are none, in words. */
  readonly nextFailed: string | null;
  readonly missing: boolean;
}): ReactNode {
  const t = useScheduleT();
  const locale = useLocale();
  const moment = useMoment(form.timeZone);
  const { when } = form;
  // A cron written elsewhere stays a choice while the form is open.
  const [written] = useState(when.every === 'other' ? when : null);
  const plain: Chosen = when.every === 'other' ? START : when;
  const set = (part: Partial<Chosen>): void => change({ when: { ...plain, ...part } });
  const every = EVERY.filter((one) => one !== 'hour' || leastMinutes <= 60 || when.every === 'hour');
  const days: readonly (number | 'L')[] = [...Array.from({ length: LAST_DAY }, (_, at) => at + 1), 'L'];
  return (
    <Part id="when" title={t('blocks.reportSchedule.when')}>
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="kn-report-schedule-every" label={t('blocks.reportSchedule.every')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="kn-report-schedule-every"
              value={when.every}
              onChange={({ target }) => {
                const chosen = target.value as When['every'];
                if (chosen === 'other') {
                  if (written !== null) change({ when: written });
                } else set({ every: chosen });
              }}
            >
              {every.map((one) => (
                <option key={one} value={one}>
                  {t(`blocks.reportSchedule.every.${one}`)}
                </option>
              ))}
              {written === null ? null : <option value="other">{t('blocks.reportSchedule.every.other')}</option>}
            </NativeSelect>
          )}
        </Field>
        {when.every === 'other' ? (
          <p data-testid="kn-report-schedule-words" className="m-0 self-end pb-2 text-sm">
            {cronWords(when.cron, t, locale)}
          </p>
        ) : when.every === 'hour' ? (
          <Field id="kn-report-schedule-minute" label={t('blocks.reportSchedule.minute')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="kn-report-schedule-minute"
                value={when.time.minute}
                onChange={({ target }) => set({ time: { ...when.time, minute: Number(target.value) } })}
              >
                {[...new Set([0, 15, 30, 45, when.time.minute])]
                  .sort((a, b) => a - b)
                  .map((minute) => (
                    <option key={minute} value={minute}>
                      {`:${two(minute)}`}
                    </option>
                  ))}
              </NativeSelect>
            )}
          </Field>
        ) : (
          <Field id="kn-report-schedule-at" label={t('blocks.reportSchedule.at')}>
            {(aria) => (
              <Input
                {...aria}
                type="time"
                required
                testId="kn-report-schedule-at"
                value={`${two(when.time.hour)}:${two(when.time.minute)}`}
                onChange={({ target }) => {
                  const [hour, minute] = target.value.split(':').map(Number);
                  // Empty while a person is still writing it: the last time stays.
                  if (hour !== undefined && minute !== undefined) set({ time: { hour, minute } });
                }}
              />
            )}
          </Field>
        )}
      </div>
      {when.every === 'week' ? (
        <fieldset className="m-0 border-0 p-0" aria-describedby={missing ? 'kn-report-schedule-days-error' : undefined}>
          <legend className="mb-1 p-0 font-medium text-muted-fg text-xs">{t('blocks.reportSchedule.on')}</legend>
          <div className="flex flex-wrap gap-1">
            {WEEK.map((day) => {
              const on = when.weekdays.includes(day);
              return (
                <Button
                  key={day}
                  size="sm"
                  variant={on ? 'primary' : 'secondary'}
                  className="min-w-12"
                  testId={`kn-report-schedule-weekday-${day}`}
                  aria-pressed={on}
                  title={weekdayName(locale, day)}
                  onClick={() =>
                    set({ weekdays: on ? when.weekdays.filter((one) => one !== day) : [...when.weekdays, day] })
                  }
                >
                  {weekdayName(locale, day, 'short')}
                </Button>
              );
            })}
          </div>
          {missing ? (
            <p id="kn-report-schedule-days-error" className="m-0 mt-1 text-danger text-xs">
              {t('blocks.reportSchedule.how.needed')}
            </p>
          ) : null}
        </fieldset>
      ) : null}
      {when.every === 'month' || when.every === 'quarter' ? (
        <Field id="kn-report-schedule-day" label={t('blocks.reportSchedule.onDay')}>
          {(aria) => (
            <NativeSelect
              {...aria}
              testId="kn-report-schedule-day"
              className="sm:max-w-48"
              value={when.day}
              onChange={({ target }) => set({ day: target.value === 'L' ? 'L' : Number(target.value) })}
            >
              {days.map((day) => (
                <option key={day} value={day}>
                  {day === 'L' ? t('blocks.reportSchedule.lastDay') : day}
                </option>
              ))}
            </NativeSelect>
          )}
        </Field>
      ) : null}
      <div className="grid gap-4 sm:grid-cols-2">
        <Field id="kn-report-schedule-zone" label={t('blocks.reportSchedule.zone')}>
          {(aria) => (
            <Combobox
              {...aria}
              testId="kn-report-schedule-zone"
              value={form.timeZone}
              selectedLabel={form.timeZone.replaceAll('_', ' ')}
              debounceMs={0}
              search={zones}
              onChange={(zone) => {
                if (zone !== null) change({ timeZone: zone });
              }}
            />
          )}
        </Field>
        {calendars.length === 0 && form.calendar === null ? null : (
          <Field id="kn-report-schedule-calendar" label={t('blocks.reportSchedule.calendar')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="kn-report-schedule-calendar"
                value={form.calendar ?? ''}
                onChange={({ target }) =>
                  change({
                    calendar: target.value === '' ? null : target.value,
                    ...(form.calendar === null ? { onNonWorkingDay: 'next' as const } : {}),
                  })
                }
              >
                <option value="">{t('blocks.reportSchedule.calendar.none')}</option>
                {form.calendar === null || calendars.some(({ key }) => key === form.calendar) ? null : (
                  <option value={form.calendar}>{form.calendar}</option>
                )}
                {calendars.map(({ key, name }) => (
                  <option key={key} value={key}>
                    {name}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
        )}
        {form.calendar === null ? null : (
          <Field id="kn-report-schedule-day-off" label={t('blocks.reportSchedule.dayOff')}>
            {(aria) => (
              <NativeSelect
                {...aria}
                testId="kn-report-schedule-day-off"
                value={form.onNonWorkingDay}
                onChange={({ target }) => change({ onNonWorkingDay: target.value as Form['onNonWorkingDay'] })}
              >
                {DAYS_OFF.map((one) => (
                  <option key={one} value={one}>
                    {t(`blocks.reportSchedule.dayOff.${one}`)}
                  </option>
                ))}
              </NativeSelect>
            )}
          </Field>
        )}
      </div>
      <div data-testid="kn-report-schedule-next" aria-live="polite" className="min-h-10 text-sm">
        <h3 className="m-0 font-medium text-muted-fg text-xs">{t('blocks.reportSchedule.next')}</h3>
        {nextFailed !== null ? (
          <p className="m-0 mt-1 text-danger">{nextFailed}</p>
        ) : next !== undefined && next.length === 0 ? (
          <p className="m-0 mt-1">{t('blocks.reportSchedule.next.none')}</p>
        ) : (
          <ol
            className={cn('m-0 mt-1 flex list-none flex-wrap gap-x-4 gap-y-1 p-0', next === undefined && 'invisible')}
          >
            {(next ?? []).map((at) => (
              <li key={at}>
                <time dateTime={at}>{moment(at)}</time>
              </li>
            ))}
          </ol>
        )}
      </div>
    </Part>
  );
}
