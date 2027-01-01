/** "Schedule and deliver" (kn-dev spec p11/06 R27, R28, R3, R22, R23). */
import { ApiError } from '@kn/sdk';
import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { beforeAll, describe, expect, it, vi } from 'vitest';
import { ALL_ALLOWED } from '../testing/fixtures.ts';
import { renderBlock } from '../testing/render.tsx';
import { askedRuns, ReportCore } from '../testing/reportCore.tsx';
import { fakeSchedulePort, ME, optionsOf, REPORT, REPORT_ID, refusal, scheduleOf } from '../testing/reportSchedule.ts';
import { loadTestReportCore } from '../testing/testCore.ts';
import type { SchedulePort } from './port.ts';
import { ReportSchedule } from './ScheduleForm.tsx';
import type { Schedule } from './types.ts';

const PRESETS = { 'kn.date-range.preset.this-month': 'This month', 'kn.date-range.preset.last-month': 'Last month' };
const id = (part: string): string => `kn-report-schedule-${part}`;
const by = (part: string): HTMLElement => screen.getByTestId(id(part));
const choose = (part: string, value: string): void => void fireEvent.change(by(part), { target: { value } });

beforeAll(async () => {
  await loadTestReportCore();
});

async function open(
  change: Partial<SchedulePort> = {},
  more: { readonly stored?: Schedule; readonly query?: Record<string, string>; readonly exports?: boolean } = {},
) {
  const base = fakeSchedulePort(change, more.stored);
  const port = { ...base, create: vi.fn(base.create), update: vi.fn(base.update), test: vi.fn(base.test) };
  const view = renderBlock(
    <ReportCore>
      <ReportSchedule
        port={port}
        {...(more.stored === undefined ? { report: REPORT_ID } : { schedule: more.stored.id })}
      />
    </ReportCore>,
    {
      userId: ME,
      messages: PRESETS,
      query: more.query ?? {},
      permissions: {
        ...ALL_ALLOWED,
        systemPermissions: { ...ALL_ALLOWED.systemPermissions, EXPORT_REPORTS: more.exports !== false },
      },
    },
  );
  await waitFor(() => expect(screen.queryByTestId(id('loading'))).toBeNull());
  return { ...view, port };
}

const start = (): void => void fireEvent.click(by('start'));
const add = async (text: string): Promise<void> => {
  const user = userEvent.setup();
  await user.click(by('add'));
  await user.keyboard(text);
  await screen.findByRole('option', { name: /·/ });
  await user.keyboard('{ArrowDown}{Enter}');
};

describe('a new schedule (R27)', () => {
  it('starts weekly on Monday at 8:00, in their zone, to them, by mail and inbox', async () => {
    const { port, navigate } = await open();
    expect(by('recipient').textContent).toContain('You');
    start();
    await waitFor(() => expect(navigate).toHaveBeenCalledWith('core.app.report-schedule-runs', { id: 'rsc_1' }));
    expect(port.create.mock.calls[0]).toEqual([
      REPORT_ID,
      {
        name: null,
        cron: '0 8 * * 1',
        timeZone: Intl.DateTimeFormat().resolvedOptions().timeZone,
        calendar: null,
        onNonWorkingDay: 'run',
        parameters: {},
        condition: null,
        channels: ['email', 'in-app'],
        attach: [],
        summary: true,
        data: 'own',
        recipients: [{ kind: 'user', id: ME }],
      },
    ]);
  });

  it('shows its next three times, and asks for a day when none is left', async () => {
    await open();
    await waitFor(() => expect(within(by('next')).getAllByRole('listitem')).toHaveLength(3));
    fireEvent.click(by('weekday-1'));
    expect(screen.getByText('Choose at least one.')).toBeTruthy();
    start();
    expect(by('failure').textContent).toContain('Something is missing');
  });

  it('says why there are no next times', async () => {
    await open({ preview: async () => Promise.reject(refusal(400, 'VALIDATION_FAILED', 'reportScheduleTooOften')) });
    await waitFor(() => expect(by('next').textContent).toContain('at least 15 minutes'));
  });

  it('says that with a condition only they get the sentences written by AI', async () => {
    const condition = { dataset: 'deals', of: 'total', is: 'notEmpty' } as const;
    const { unmount } = await open({}, { stored: scheduleOf({ condition }) });
    expect(by('summary-note').textContent).toContain('only you');
    fireEvent.click(by('summary'));
    expect(screen.queryByTestId(id('summary-note'))).toBeNull();
    unmount();
    await open({}, { stored: scheduleOf({}, 'rsc_2') });
    expect(screen.queryByTestId(id('summary-note'))).toBeNull();
  });

  it('takes the values of the page it came from', async () => {
    const { port } = await open({}, { query: { 'p.region': 'north' } });
    expect((by('value-region') as HTMLSelectElement).value).toBe('north');
    expect((by('value-period') as HTMLSelectElement).value).toBe('this-month');
    choose('value-period', 'last-month');
    start();
    await waitFor(() => expect(port.create).toHaveBeenCalled());
    expect(port.create.mock.calls[0]?.[1].parameters).toEqual({ region: 'north', period: { preset: 'last-month' } });
  });

  it('goes back to the report with the values it came with', async () => {
    const { navigate } = await open({}, { query: { 'p.region': 'north' } });
    choose('value-region', '');
    fireEvent.click(screen.getByRole('link', { name: 'Cancel' }));
    expect(navigate).toHaveBeenCalledWith('core.app.report', { id: REPORT_ID }, { query: { 'p.region': 'north' } });
  });

  it('builds the picture with the chosen values, and shows no choices in it', async () => {
    await open();
    choose('value-region', 'north');
    await waitFor(() => expect(askedRuns.at(-1)).toMatchObject({ region: 'north' }));
    await waitFor(() => expect(within(by('picture')).getByTestId('kn-report-body')).toBeTruthy());
    expect(within(by('picture')).queryByTestId('kn-report-parameters')).toBeNull();
  });

  it('keeps a month, a working calendar and the files', async () => {
    const { port } = await open({ calendars: async () => [{ key: 'office', name: 'Office days' }] });
    choose('every', 'month');
    choose('day', 'L');
    fireEvent.change(by('at'), { target: { value: '07:30' } });
    choose('calendar', 'office');
    fireEvent.click(by('file-pdf'));
    fireEvent.click(by('channel-push'));
    expect(by('attached').textContent).toBe('Attached: PDF');
    start();
    await waitFor(() => expect(port.create).toHaveBeenCalled());
    expect(port.create.mock.calls[0]?.[1]).toMatchObject({
      cron: '30 7 L * *',
      calendar: 'office',
      onNonWorkingDay: 'next',
      attach: [{ format: 'pdf' }],
      channels: ['email', 'in-app', 'push'],
    });
  });

  it('offers no files to who may not take reports away', async () => {
    await open({}, { exports: false });
    expect(screen.queryByTestId(id('files'))).toBeNull();
  });

  it('is not offered where sending is off', async () => {
    await open({ options: async () => optionsOf({ schedules: false }) });
    expect(by('off')).toBeTruthy();
  });

  it('says what the server refused', async () => {
    await open({ create: async () => Promise.reject(refusal(409, 'QUOTA_EXCEEDED')) });
    start();
    expect((await screen.findByTestId(id('failure'))).textContent).toContain('as many schedules as it may have');
  });
});

describe('only when (R5–R7)', () => {
  it('looks at a figure, and needs an amount', async () => {
    const { port } = await open();
    await waitFor(() => expect(document.querySelector('[data-component="kn.chart"]')).toBeTruthy());
    fireEvent.click(by('send-only'));
    choose('is', 'risesBy');
    start();
    expect(screen.getByText('Write a number.')).toBeTruthy();
    expect(port.create).not.toHaveBeenCalled();
    fireEvent.change(by('amount'), { target: { value: '10' } });
    start();
    await waitFor(() => expect(port.create).toHaveBeenCalled());
    expect(port.create.mock.calls[0]?.[1].condition).toEqual({
      dataset: 'orders',
      value: 'amount',
      of: 'total',
      is: 'risesBy',
      amount: '0.1',
      repeat: 'always',
    });
  });
});

describe('who gets it (R3, R19, R22, R25, R26)', () => {
  it('names someone who cannot open the report, and shares it with them', async () => {
    const { port } = await open();
    await add('cleo');
    const shut = await screen.findByTestId(id('cannot-open'));
    expect(shut.textContent).toContain('Cleo Nkemelu cannot open this report');
    fireEvent.click(by('share'));
    await waitFor(() => expect(screen.queryByTestId(id('cannot-open'))).toBeNull());
    start();
    await waitFor(() => expect(port.create).toHaveBeenCalled());
    expect(port.create.mock.calls[0]?.[1].recipients).toEqual([
      { kind: 'user', id: ME },
      { kind: 'user', id: 'usr_3' },
    ]);
  });

  it('leaves them out instead, and removes anyone', async () => {
    await open();
    await add('cleo');
    fireEvent.click(await screen.findByTestId(id('leave-out')));
    expect(screen.getAllByTestId(id('recipient'))).toHaveLength(1);
    fireEvent.click(by('remove'));
    start();
    expect(by('nobody')).toBeTruthy();
  });

  it('tells who does not keep the report only that others may not get it', async () => {
    await open({
      report: async () => ({ ...REPORT, keeps: false }),
      preview: async () => ({ next: [], people: 2 }),
    });
    await add('ben');
    expect(screen.getByText('Only people who can open this report get it.')).toBeTruthy();
    expect(screen.queryByTestId(id('cannot-open'))).toBeNull();
  });

  it('sends to nobody else without Share Reports, and no copy without its permission', async () => {
    await open({ options: async () => optionsOf({ others: false, copies: false }) });
    expect(screen.queryByTestId(id('add'))).toBeNull();
    expect((by('data-copy') as HTMLInputElement).disabled).toBe(true);
    expect(screen.getByText(/Ask an administrator/)).toBeTruthy();
  });

  it('asks before it sends a copy, and says to how many', async () => {
    const { port } = await open();
    await add('ben');
    fireEvent.click(by('data-copy'));
    await waitFor(() => expect(by('count').textContent).toBe('It goes to 2 people.'));
    start();
    const dialog = await screen.findByTestId(id('confirm'));
    expect(dialog.textContent).toContain('figures from your records to 2 people');
    expect(port.create).not.toHaveBeenCalled();
    fireEvent.click(by('confirm-yes'));
    await waitFor(() => expect(port.create).toHaveBeenCalled());
    expect(port.create.mock.calls[0]?.[1]).toMatchObject({ data: 'copy', confirmed: true });
  });

  it('takes an outside address only with a copy, and only at a listed domain', async () => {
    await open({ options: async () => optionsOf({ domains: ['partner.example'], chat: ['orders-team'] }) });
    expect(screen.queryByTestId(id('address'))).toBeNull();
    fireEvent.click(by('data-copy'));
    fireEvent.change(by('address'), { target: { value: 'ann@other.example' } });
    fireEvent.click(by('address-add'));
    expect(screen.getByText('This is not an address at partner.example.')).toBeTruthy();
    fireEvent.change(by('address'), { target: { value: 'ann@partner.example' } });
    fireEvent.click(by('address-add'));
    choose('chat', 'orders-team');
    expect(screen.getAllByTestId(id('recipient')).map((row) => row.textContent)).toEqual([
      expect.stringContaining('You'),
      expect.stringContaining('ann@partner.example'),
      expect.stringContaining('orders-team'),
    ]);
    fireEvent.click(by('data-own'));
    expect(screen.getAllByTestId(id('recipient'))).toHaveLength(2);
  });
});

describe('a test (R28)', () => {
  it('sends what the form holds to them, and says so', async () => {
    const { port } = await open();
    fireEvent.click(by('channel-in-app'));
    fireEvent.click(by('test'));
    expect(await screen.findByText('A test is on its way to you.')).toBeTruthy();
    expect(port.test.mock.calls[0]).toEqual([REPORT_ID, expect.objectContaining({ channels: ['email'] })]);
    expect(port.test.mock.calls[0]?.[1]).not.toHaveProperty('recipients');
  });

  it('says when there were too many', async () => {
    await open({ test: async () => Promise.reject(refusal(429, 'REPORT_TEST_LIMIT')) });
    fireEvent.click(by('test'));
    expect((await screen.findByTestId(id('failure'))).textContent).toContain('many tests this hour');
  });
});

describe('a stored schedule', () => {
  it('is changed in place', async () => {
    const stored = scheduleOf({
      name: 'Monday orders',
      cron: '*/20 9-17 * * 1-5',
      recipients: [{ kind: 'user', id: 'usr_2', name: 'Ben Ortiz', stopped: true }] as never,
    });
    const { port, navigate } = await open({}, { stored });
    expect((by('name') as HTMLInputElement).value).toBe('Monday orders');
    expect((by('every') as HTMLSelectElement).value).toBe('other');
    expect(by('recipient').textContent).toContain('Stopped by them');
    start();
    await waitFor(() => expect(navigate).toHaveBeenCalledWith('core.app.report-schedule-runs', { id: 'rsc_1' }));
    expect(port.update.mock.calls[0]?.[1]).toMatchObject({ cron: '*/20 9-17 * * 1-5', name: 'Monday orders' });
    expect(port.update.mock.calls[0]?.[1]).not.toHaveProperty('active');
  });

  it('is confirmed again when a copy changed (R23)', async () => {
    const stored = scheduleOf({ data: 'copy', active: false, pausedReason: 'copyChanged' });
    const { port } = await open({}, { stored });
    expect(by('note').textContent).toContain('confirm it again');
    expect(by('start').textContent).toBe('Confirm and start again');
    start();
    fireEvent.click(await screen.findByTestId(id('confirm-yes')));
    await waitFor(() => expect(port.update).toHaveBeenCalled());
    expect(port.update.mock.calls[0]?.[1].confirmed).toBe(true);
  });

  it('cannot be started once an administrator stopped it (R24)', async () => {
    await open({}, { stored: scheduleOf({ active: false, pausedReason: 'stoppedByAdmin' }) });
    expect(by('note').textContent).toContain('An administrator stopped');
    expect((by('start') as HTMLButtonElement).disabled).toBe(true);
  });

  it('that is not theirs is not there', async () => {
    await open({ schedule: async () => Promise.reject(refusal(404, 'NOT_FOUND')) }, { stored: scheduleOf() });
    expect(by('gone')).toBeTruthy();
  });

  it('that did not load can be read again', async () => {
    const schedule = vi
      .fn<SchedulePort['schedule']>()
      .mockRejectedValueOnce(new ApiError({ kind: 'network' } as never))
      .mockResolvedValue(scheduleOf());
    await open({ schedule }, { stored: scheduleOf() });
    fireEvent.click(screen.getByRole('button', { name: 'Try again' }));
    expect(await screen.findByTestId(id('start'))).toBeTruthy();
  });
});
