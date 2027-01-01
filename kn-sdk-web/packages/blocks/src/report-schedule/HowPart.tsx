/** How it arrives: the ways, the files and the sentences (kn-dev spec p11/06 R17, R18). */
import { Checkbox, Field, NativeSelect } from '@kn/ui';
import type { ReactNode } from 'react';
import { Part, useScheduleT } from './context.tsx';
import { type Form, toggled } from './form.ts';
import type { Channel, Format, Page } from './types.ts';

const CHANNELS: readonly Channel[] = ['email', 'in-app', 'push'];
export const FORMATS: readonly Format[] = ['pdf', 'xlsx', 'csv'];

function Check({
  id,
  label,
  on,
  onChange,
}: {
  readonly id: string;
  readonly label: string;
  readonly on: boolean;
  readonly onChange: (on: boolean) => void;
}): ReactNode {
  return (
    <div className="flex items-center gap-2 text-sm">
      <Checkbox id={id} testId={id} checked={on} onCheckedChange={(next) => onChange(next === true)} />
      <label htmlFor={id}>{label}</label>
    </div>
  );
}

export function HowPart({
  form,
  change,
  page,
  files,
  summaries,
  missing,
}: {
  readonly form: Form;
  readonly change: (part: Partial<Form>) => void;
  readonly page: Page;
  /** They may take reports away as files. */
  readonly files: boolean;
  readonly summaries: boolean;
  readonly missing: boolean;
}): ReactNode {
  const t = useScheduleT();
  const csv = form.attach.find(({ format }) => format === 'csv');
  const tables = page.datasets.filter(({ status }) => status === 'ok');
  return (
    <Part id="how" title={t('blocks.reportSchedule.how')}>
      <fieldset
        className="m-0 flex flex-col gap-2 border-0 p-0"
        aria-describedby={missing ? 'kn-report-schedule-channels-error' : 'kn-report-schedule-channels-note'}
      >
        <legend className="sr-only">{t('blocks.reportSchedule.how')}</legend>
        {CHANNELS.map((channel) => (
          <Check
            key={channel}
            id={`kn-report-schedule-channel-${channel}`}
            label={t(`blocks.reportSchedule.how.${channel}`)}
            on={form.channels.includes(channel)}
            onChange={(on) =>
              change({ channels: CHANNELS.filter((one) => (one === channel ? on : form.channels.includes(one))) })
            }
          />
        ))}
        {missing ? (
          <p id="kn-report-schedule-channels-error" className="m-0 text-danger text-xs">
            {t('blocks.reportSchedule.how.needed')}
          </p>
        ) : null}
        <p id="kn-report-schedule-channels-note" className="m-0 text-muted-fg text-xs">
          {t('blocks.reportSchedule.how.note')}
        </p>
      </fieldset>
      {form.channels.includes('email') && (files || form.attach.length > 0) ? (
        <fieldset data-testid="kn-report-schedule-files" className="m-0 flex flex-col gap-2 border-0 p-0">
          <legend className="mb-1 p-0 font-medium text-sm">{t('blocks.reportSchedule.files')}</legend>
          {FORMATS.map((format) => (
            <Check
              key={format}
              id={`kn-report-schedule-file-${format}`}
              label={t(`blocks.reportSchedule.files.${format}`)}
              on={form.attach.some((one) => one.format === format)}
              onChange={(on) =>
                change({ attach: toggled(form.attach, format, on, tables.length > 1 ? tables[0]?.key : undefined) })
              }
            />
          ))}
          {csv !== undefined && tables.length > 1 ? (
            <Field id="kn-report-schedule-csv" label={t('blocks.reportSchedule.files.csvOf')}>
              {(aria) => (
                <NativeSelect
                  {...aria}
                  testId="kn-report-schedule-csv"
                  className="sm:max-w-64"
                  value={csv.dataset ?? ''}
                  onChange={({ target }) => change({ attach: toggled(form.attach, 'csv', true, target.value) })}
                >
                  {tables.map(({ key, title }) => (
                    <option key={key} value={key}>
                      {title}
                    </option>
                  ))}
                </NativeSelect>
              )}
            </Field>
          ) : null}
          <p className="m-0 text-muted-fg text-xs">{t('blocks.reportSchedule.files.note')}</p>
        </fieldset>
      ) : null}
      {summaries && page.summary === true ? (
        <Check
          id="kn-report-schedule-summary"
          label={t('blocks.reportSchedule.summary')}
          on={form.summary}
          onChange={(summary) => change({ summary })}
        />
      ) : null}
      {summaries && page.summary === true && form.summary && form.only !== null && form.data === 'own' ? (
        <p data-testid="kn-report-schedule-summary-note" className="m-0 text-muted-fg text-xs">
          {t('blocks.reportSchedule.summary.note')}
        </p>
      ) : null}
    </Part>
  );
}
