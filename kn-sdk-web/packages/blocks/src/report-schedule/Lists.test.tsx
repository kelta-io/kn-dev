/** The Scheduled tab and the administrator's list (kn-dev spec p11/06 R19, R24, R30). */
import { fireEvent, screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { ALL_ALLOWED } from '../testing/fixtures.ts';
import { renderBlock } from '../testing/render.tsx';
import { fakeSchedulePort, refusal, scheduleOf, subscriptionOf } from '../testing/reportSchedule.ts';
import { ReportScheduleList } from './Lists.tsx';
import type { SchedulePort } from './port.ts';

const id = (part: string): string => `kn-report-schedules-${part}`;

function open(scope: 'mine' | 'workspace', change: Partial<SchedulePort> = {}, manages = false) {
  const base = fakeSchedulePort(change);
  const port = { ...base, stop: vi.fn(base.stop), stopForAll: vi.fn(base.stopForAll) };
  const permissions = {
    ...ALL_ALLOWED,
    systemPermissions: { ...ALL_ALLOWED.systemPermissions, MANAGE_REPORTS: manages },
  };
  return { ...renderBlock(<ReportScheduleList scope={scope} port={port} />, { permissions }), port };
}

describe('the Scheduled tab (R30)', () => {
  it('lists what they send, and what they get from others', async () => {
    open('mine');
    const row = await screen.findByTestId(id('row'));
    expect(row.textContent).toContain('Orders by region');
    expect(row.textContent).toContain('Every Monday at');
    const [got, ...others] = await screen.findAllByTestId(id('subscription'));
    expect(others).toEqual([]);
    expect(got?.textContent).toContain('Stock by venue');
    expect(got?.textContent).toContain('Sent by Ben Ortiz');
    expect(screen.queryByTestId(id('all'))).toBeNull();
  });

  it('says which flow sends one', async () => {
    open('mine', {
      subscriptions: async () => ({
        rows: [subscriptionOf('rfs_1', { flow: 'weekly-rounds', cron: null, timeZone: null })],
        more: false,
      }),
    });
    const got = await screen.findByTestId(id('subscription'));
    expect(got.textContent).toContain('Sent by the flow weekly-rounds');
    expect(got.textContent).toContain('when the flow runs');
  });

  it('stops one, and gets it again', async () => {
    const { port } = open('mine');
    fireEvent.click(await screen.findByRole('button', { name: 'Stop getting Stock by venue' }));
    const again = await screen.findByRole('button', { name: 'Get it again: Stock by venue' });
    expect(port.stop).toHaveBeenLastCalledWith('rsc_2', true);
    expect(screen.getByText('You no longer get Stock by venue.')).toBeTruthy();
    fireEvent.click(again);
    await screen.findByRole('button', { name: 'Stop getting Stock by venue' });
    expect(port.stop).toHaveBeenLastCalledWith('rsc_2', false);
  });

  it('says so when a stop did not work, and keeps the row', async () => {
    open('mine', { stop: async () => Promise.reject(refusal(500, 'INTERNAL')) });
    fireEvent.click(await screen.findByTestId(id('stop')));
    expect((await screen.findByRole('alert')).textContent).toContain("didn't work");
    expect(screen.getByTestId(id('stop')).textContent).toBe('Stop');
  });

  it('names no report they can no longer open, and a sender who left', async () => {
    open('mine', {
      subscriptions: async () => ({
        rows: [subscriptionOf('rsc_9', { reportTitle: null, senderName: null, conditional: true, copy: true })],
        more: false,
      }),
    });
    const row = await screen.findByTestId(id('subscription'));
    expect(row.textContent).toContain('A report you cannot open');
    expect(row.textContent).toContain('Sent by a former member');
    expect(within(row).queryByRole('link')).toBeNull();
  });

  it('says why one is paused and that one failed', async () => {
    open('mine', {
      schedules: async () => ({
        rows: [
          scheduleOf({ active: false, pausedReason: 'failing' }, 'rsc_a'),
          scheduleOf({ lastResult: 'failed' }, 'rsc_b'),
        ],
        more: false,
      }),
      subscriptions: async () => ({ rows: [], more: false }),
    });
    const [paused, failed] = await screen.findAllByTestId(id('row'));
    expect(paused?.textContent).toContain('It failed several times in a row');
    expect(failed?.textContent).toContain('Its last run failed.');
    expect(await screen.findByText('Nobody sends you a report')).toBeTruthy();
  });

  it('still offers the next page when this one shows nothing', async () => {
    open('mine', {
      subscriptions: async (page) => ({ rows: [subscriptionOf(`rsc_${page}`, { mine: page === 1 })], more: page < 2 }),
    });
    fireEvent.click(await screen.findByTestId(id('more')));
    expect(await screen.findByTestId(id('subscription'))).toBeTruthy();
  });
});

describe('the list of the workspace (R24)', () => {
  it('is for Manage Reports only, and the tab links to it then', async () => {
    const { unmount } = open('workspace');
    expect(screen.getByTestId(id('forbidden'))).toBeTruthy();
    unmount();
    open('mine', {}, true);
    expect(screen.getByTestId(id('all')).getAttribute('href')).toContain('core.app.report-schedules');
  });

  it('says who sends what how widely, and stops one after a question', async () => {
    const { port } = open('workspace', {}, true);
    const rows = await screen.findAllByTestId(id('registration'));
    expect(rows[1]?.textContent).toContain('Ben Ortiz');
    expect(rows[1]?.textContent).toContain("A copy of the sender's figures");
    expect(rows[1]?.textContent).toContain('Outside: partner.example');
    // Nothing in it opens a report.
    expect(screen.queryByRole('link')).toBeNull();
    fireEvent.click(screen.getByRole('button', { name: 'Stop Stock by venue of Ben Ortiz' }));
    expect((await screen.findByTestId(id('stop-dialog'))).textContent).toContain('Ben Ortiz cannot start');
    expect(port.stopForAll).not.toHaveBeenCalled();
    fireEvent.click(screen.getByTestId(id('stop-yes')));
    await waitFor(() => expect(port.stopForAll).toHaveBeenCalledWith('rsc_3'));
    await waitFor(() => expect(screen.getAllByTestId(id('stop-all'))).toHaveLength(1));
  });
});
