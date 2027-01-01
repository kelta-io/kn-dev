/** `kn.timeline` in activity mode through the shared core (kn-dev spec p8/25 R20–R22). */
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { body, entry, list, NOTES_SOURCE, recordPage, USER } from '../testing/entries.tsx';
import { jsonResponse } from '../testing/fakeServer.ts';
// The component loads these as lazy chunks: loaded here, a query's wait never spends its time on them.
import '../RichTextEditor.tsx';
import './ActivityTimeline.tsx';

const NOTE = entry('n1', { entryType: 'note', body: body('Spoke to them.'), editedAt: '2026-02-02T10:00:00Z' });
const TASK = entry(
  't1',
  { entryType: 'task', title: 'Send quote', status: 'open', dueDate: '2000-01-01', createdAt: '2026-02-03T10:00:00Z' },
  { assignee: { data: { type: 'users', id: USER } } },
);

describe('kn.timeline activity (view)', () => {
  it('draws a note as text with who and when, and an overdue task with its controls', async () => {
    await recordPage({ rows: () => [TASK, NOTE] });
    await screen.findByText('Send quote');
    const [task, note] = screen
      .getAllByTestId('activity-entry')
      .filter((each) => ['task', 'note'].includes(each.getAttribute('data-kind') ?? ''));
    expect(task).toHaveTextContent('Send quote');
    expect(within(task as HTMLElement).getByTestId('activity-due')).toHaveClass('text-danger');
    expect(within(task as HTMLElement).getByTestId('activity-assignee')).toHaveTextContent('Ada Lovelace');
    expect(within(task as HTMLElement).getByTestId('activity-toggle-done')).toHaveTextContent('Mark done');
    expect(note).toHaveTextContent('Spoke to them.');
    expect(note).toHaveTextContent('Ada Lovelace');
    expect(note).toHaveTextContent('edited');
  });

  it('completes a task with a PATCH of its status', async () => {
    const user = userEvent.setup();
    const harness = await recordPage({
      rows: () => [TASK],
      answer: (request) => (request.method === 'PATCH' ? jsonResponse(200, { data: TASK }) : undefined),
    });
    await user.click(await screen.findByTestId('activity-toggle-done'));
    await harness.settle();
    const patch = harness.server.requests.find((request) => request.method === 'PATCH');
    expect(patch?.path).toBe('/api/record-entries/t1');
    expect(patch?.body).toMatchObject({ data: { attributes: { status: 'done' } } });
  });

  it('asks before it deletes', async () => {
    const user = userEvent.setup();
    const harness = await recordPage({
      rows: () => [NOTE],
      answer: (request) => (request.method === 'DELETE' ? new Response(null, { status: 204 }) : undefined),
    });
    await user.click(await screen.findByTestId('activity-remove'));
    await harness.settle();
    expect(harness.server.requests.some((request) => request.method === 'DELETE')).toBe(false);
    await user.click(await screen.findByTestId('confirm-dialog-confirm'));
    await harness.settle();
    expect(harness.server.requests.some((request) => request.method === 'DELETE')).toBe(true);
  });

  it('edits in place', async () => {
    const user = userEvent.setup();
    const harness = await recordPage({ rows: () => [TASK] });
    await user.click(await screen.findByTestId('activity-edit-button'));
    await harness.settle();
    const form = within(screen.getByTestId('activity-edit'));
    expect(form.getByRole('textbox', { name: /title/i })).toHaveValue('Send quote');
    await user.click(form.getByRole('button', { name: 'Cancel' }));
    await harness.settle();
    expect(screen.queryByTestId('activity-edit')).not.toBeInTheDocument();
  });

  it('names a failing source with its own Retry', async () => {
    const state = { failing: true };
    const harness = await recordPage({
      answer: (request) =>
        request.path === '/api/record-entries' && state.failing ? jsonResponse(500, { errors: [] }) : undefined,
    });
    const failure = await screen.findByTestId('activity-failure');
    expect(failure).toHaveTextContent('Notes and tasks could not be loaded.');
    state.failing = false;
    await userEvent.click(within(failure).getByRole('button', { name: 'Retry' }));
    await harness.settle();
    await waitFor(() => expect(screen.queryByTestId('activity-failure')).not.toBeInTheDocument());
  });

  it('opens a version in the History tab from its title', async () => {
    const versions = {
      ...NOTES_SOURCE,
      id: 'record-versions',
      attributes: {
        name: 'record-versions',
        order: 1,
        kind: 'versions',
        path: '/api/{collection}/{id}/_history',
        params: {},
      },
    };
    await recordPage({
      tracked: true,
      answer: (request) => {
        if (request.path === '/api/activity-sources') return list([versions]);
        if (request.path.endsWith('/_history')) {
          return list([
            {
              type: 'record-versions',
              id: 'v2',
              attributes: {
                versionNumber: 2,
                changeType: 'UPDATED',
                changedFields: ['title'],
                createdAt: '2026-01-02T00:00:00Z',
              },
            },
          ]);
        }
        return undefined;
      },
    });
    await userEvent.click(await screen.findByRole('link', { name: 'Updated 1 field: title' }));
    expect(screen.getByRole('tab', { name: 'History' })).toHaveAttribute('aria-selected', 'true');
  });
});
