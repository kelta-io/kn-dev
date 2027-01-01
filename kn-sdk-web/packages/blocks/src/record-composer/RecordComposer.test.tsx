/** `kn.record-composer` through the shared core (kn-dev spec p8/25 R23, R24). */
import { screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it } from 'vitest';
import { entry, RECORD, recordPage } from '../testing/entries.tsx';
import { jsonResponse } from '../testing/fakeServer.ts';
// The component loads these as lazy chunks: loaded here, a query's wait never spends its time on them.
import '../RichTextEditor.tsx';
import '../timeline/ActivityTimeline.tsx';

const posts = (requests: readonly { method: string; path: string; body?: unknown }[]) =>
  requests.filter((request) => request.method === 'POST' && request.path === '/api/record-entries');

describe('kn.record-composer (view)', () => {
  it('opens on focus, adds a task and shows it on the timeline', async () => {
    const user = userEvent.setup();
    const created: unknown[] = [];
    const harness = await recordPage({
      composer: ['task'],
      rows: () => created,
      answer: (request) => {
        if (request.method !== 'POST' || request.path !== '/api/record-entries') return undefined;
        const row = entry('e1', { entryType: 'task', title: 'Call back', status: 'open' });
        created.push(row);
        return jsonResponse(201, { data: row });
      },
    });
    const placeholder = await screen.findByTestId('composer-placeholder');
    expect(placeholder).toHaveAttribute('placeholder', 'Add a note');
    await user.click(placeholder);
    await harness.settle();
    const form = within(screen.getByTestId('record-composer'));
    expect(screen.getByTestId('composer-submit')).toBeDisabled();
    const title = form.getByRole('textbox', { name: /title/i });
    await waitFor(() => expect(title).toHaveFocus());
    await user.type(title, 'Call back');
    await harness.settle();
    await user.click(screen.getByTestId('composer-submit'));
    await harness.settle();
    expect(posts(harness.server.requests)[0]?.body).toEqual({
      data: {
        type: 'record-entries',
        attributes: { entryType: 'task', title: 'Call back' },
        relationships: { record: { data: { type: 'tasks', id: RECORD } } },
      },
    });
    expect(await within(screen.getByTestId('record-activity')).findByText('Call back')).toBeInTheDocument();
    // The form is cleared and collapsed again.
    expect(screen.getByTestId('composer-placeholder')).toBeInTheDocument();
  });

  it("keeps the draft and shows the server's detail on a refusal", async () => {
    const user = userEvent.setup();
    const harness = await recordPage({
      composer: ['task'],
      answer: (request) =>
        request.method === 'POST' && request.path === '/api/record-entries'
          ? jsonResponse(422, { errors: [{ code: 'ENTRY_LIMIT_REACHED', detail: 'No more entries here.' }] })
          : undefined,
    });
    await user.click(await screen.findByTestId('composer-placeholder'));
    await harness.settle();
    const title = within(screen.getByTestId('record-composer')).getByRole('textbox', { name: /title/i });
    await user.type(title, 'One more');
    await harness.settle();
    await user.click(screen.getByTestId('composer-submit'));
    await harness.settle();
    expect(screen.getByTestId('composer-failure')).toHaveTextContent('No more entries here.');
    expect(title).toHaveValue('One more');
  });

  it('switches between a note and a task, and Cancel collapses it', async () => {
    const user = userEvent.setup();
    const harness = await recordPage();
    await user.click(await screen.findByTestId('composer-placeholder'));
    await harness.settle();
    expect(screen.getByTestId('composer-type-note')).toHaveAttribute('aria-pressed', 'true');
    await user.click(screen.getByTestId('composer-type-task'));
    await harness.settle();
    expect(screen.getByTestId('composer-type-task')).toHaveAttribute('aria-pressed', 'true');
    expect(within(screen.getByTestId('record-composer')).getByRole('textbox', { name: /title/i })).toBeInTheDocument();
    await user.click(screen.getByTestId('composer-cancel'));
    await harness.settle();
    expect(screen.getByTestId('composer-placeholder')).toBeInTheDocument();
  });

  it('draws nothing when the collection takes nothing', async () => {
    await recordPage({ composer: [] });
    expect(await screen.findByTestId('record-activity')).toBeInTheDocument();
    expect(screen.queryByTestId('record-composer')).not.toBeInTheDocument();
  });
});
