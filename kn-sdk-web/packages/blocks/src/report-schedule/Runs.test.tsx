/** "Runs and deliveries" (kn-dev spec p11/06 R13, R14, R23, R24, R29). */
import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { renderBlock } from '../testing/render.tsx';
import { deliveryOf, fakeSchedulePort, refusal, runOf, scheduleOf } from '../testing/reportSchedule.ts';
import type { SchedulePort } from './port.ts';
import { ReportScheduleRuns } from './Runs.tsx';

const id = (part: string): string => `kn-report-schedule-${part}`;
const by = (part: string): HTMLElement => screen.getByTestId(id(part));

async function open(change: Partial<SchedulePort> = {}, stored = scheduleOf()) {
  const base = fakeSchedulePort(change, stored);
  const port = { ...base, update: vi.fn(base.update), sendNow: vi.fn(base.sendNow), remove: vi.fn(base.remove) };
  const view = renderBlock(<ReportScheduleRuns schedule={stored.id} port={port} />);
  await waitFor(() => expect(screen.queryByTestId(id('runs-loading'))).toBeNull());
  return { ...view, port };
}

describe('runs and deliveries', () => {
  it('says when it runs, and pauses and starts again', async () => {
    const { port } = await open();
    expect(by('words').textContent).toContain('Every Monday at');
    expect(by('state').textContent).toBe('On');
    fireEvent.click(by('pause'));
    expect(await screen.findByTestId(id('resume'))).toBeTruthy();
    expect(port.update).toHaveBeenLastCalledWith('rsc_1', { active: false });
    expect(by('paused').textContent).toBe('You paused it.');
    expect(screen.queryByTestId(id('send-now'))).toBeNull();
    fireEvent.click(by('resume'));
    expect(await screen.findByTestId(id('pause'))).toBeTruthy();
    expect(port.update).toHaveBeenLastCalledWith('rsc_1', { active: true });
  });

  it('sends now, and lists it', async () => {
    const { port } = await open();
    await waitFor(() => expect(screen.getAllByTestId(id('run'))).toHaveLength(2));
    fireEvent.click(by('send-now'));
    await waitFor(() => expect(screen.getAllByTestId(id('run'))).toHaveLength(3));
    expect(port.sendNow).toHaveBeenCalledWith('rsc_1');
    expect(screen.getAllByTestId(id('run'))[0]?.textContent).toContain('Sent by hand');
    expect(await screen.findByText('It is being sent.')).toBeTruthy();
  });

  it('says when it was sent a moment ago', async () => {
    await open({ sendNow: async () => Promise.reject(refusal(429, 'REPORT_SCHEDULE_TOO_SOON')) });
    fireEvent.click(by('send-now'));
    expect((await screen.findByTestId(id('failure'))).textContent).toContain('a moment ago');
  });

  it('opens a run to what happened for each person, by name', async () => {
    await open({
      runs: async () => ({
        rows: [
          runOf('rsr_1', { conditional: true, recipients: 4 }),
          runOf('rsr_2', { status: 'skipped', reason: 'paused' }),
        ],
        more: false,
      }),
      deliveries: async () => ({
        rows: [
          deliveryOf('rdl_1', { refused: true }),
          deliveryOf('rdl_2', { name: null, status: 'notSent', reason: 'left', channels: [] }),
          deliveryOf('rdl_3', { name: 'Cleo Nkemelu', status: 'notSent', reason: 'paused', channels: [] }),
        ],
        more: false,
      }),
    });
    const [first, second] = await screen.findAllByTestId(id('run'));
    expect(first?.textContent).toContain('Checked for 4 people');
    expect(second?.textContent).toContain('Paused');
    const button = within(first as HTMLElement).getByRole('button');
    expect(button.getAttribute('aria-expanded')).toBe('false');
    fireEvent.click(button);
    const rows = (await screen.findAllByTestId(id('delivery'))).map((row) => row.textContent);
    expect(rows[0]).toContain('Mail to this person is being refused. It is in their Kelta inbox.');
    expect(rows[1]).toContain('Former member');
    expect(rows[1]).toContain('They are no longer active.');
    expect(rows[2]).toContain('Paused');
    fireEvent.click(button);
    expect(screen.queryByTestId(id('delivery'))).toBeNull();
  });

  it('reads the next page of runs, and of a run', async () => {
    await open({
      runs: async (_, page) => ({ rows: [runOf(`rsr_${page}`), runOf('rsr_1')], more: page < 2 }),
      deliveries: async (_, page) => ({ rows: [deliveryOf(`rdl_${page}`)], more: page < 2 }),
    });
    fireEvent.click(await screen.findByTestId(id('more')));
    await waitFor(() => expect(screen.getAllByTestId(id('run'))).toHaveLength(2));
    const [first] = screen.getAllByTestId(id('run'));
    fireEvent.click(within(first as HTMLElement).getByRole('button'));
    fireEvent.click(await screen.findByRole('button', { name: 'Show more' }));
    await waitFor(() => expect(screen.getAllByTestId(id('delivery'))).toHaveLength(2));
  });

  it('has nothing to list before the first run', async () => {
    await open({ runs: async () => ({ rows: [], more: false }) });
    expect(await screen.findByTestId(id('no-runs'))).toBeTruthy();
  });

  it('asks to look again when a copy changed, and offers no start after an administrator stopped it', async () => {
    const { unmount } = await open({}, scheduleOf({ active: false, pausedReason: 'copyChanged', data: 'copy' }));
    expect(by('look').getAttribute('href')).toContain('core.app.report-schedule-edit');
    unmount();
    await open({}, scheduleOf({ active: false, pausedReason: 'stoppedByAdmin' }));
    expect(by('state').textContent).toBe('Stopped');
    for (const part of ['look', 'resume', 'pause', 'send-now']) expect(screen.queryByTestId(id(part))).toBeNull();
  });

  it('is deleted only after a question', async () => {
    const { port, navigate } = await open();
    fireEvent.click(by('delete'));
    expect(port.remove).not.toHaveBeenCalled();
    fireEvent.click(await screen.findByTestId(id('delete-yes')));
    await waitFor(() => expect(navigate).toHaveBeenCalledWith('core.app.reports'));
    expect(port.remove).toHaveBeenCalledWith('rsc_1');
  });

  it('that is not theirs is not there', async () => {
    await open({ schedule: async () => Promise.reject(refusal(404, 'NOT_FOUND')) });
    expect(by('gone')).toBeTruthy();
  });
});
