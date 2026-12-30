// The approval record actions on the record page (kn-dev spec p3/12 C2).
import { screen, waitFor, within } from '@testing-library/react';
import { beforeAll, describe, expect, it } from 'vitest';
import {
  approvalApi as api,
  APPROVAL_COPY_EN as COPY,
  NOTHING_PENDING,
  PENDING,
  RECORD,
  APPROVAL_ROUTES as ROUTES,
} from '../testing/approvals.ts';
import { type ApiRequest, jsonApi, renderShell } from '../testing/shell.tsx';

const LABELS = ['Submit for approval', 'Approve', 'Reject', 'Recall', 'Cancel approval'];

/** The strip's buttons, in order (kn-dev spec p8/36 R32). */
const stripLabels = (): string[] =>
  screen.queryAllByTestId('record-approval-action').map((each) => each.textContent ?? '');

/** Picks a record action where the page offers it: the approval strip, else the More actions menu. */
async function pick(shell: ReturnType<typeof renderShell>, label: string): Promise<void> {
  await screen.findByTestId('field-values');
  const held = screen.queryAllByTestId('record-approval-action').find((each) => each.textContent === label);
  if (held !== undefined) {
    await shell.user.click(held);
    return;
  }
  await shell.user.click(await screen.findByRole('button', { name: /more actions/i }));
  await shell.user.click(await screen.findByRole('menuitem', { name: label }));
}

async function actionLabels(approval: unknown): Promise<string[]> {
  const shell = renderShell(RECORD, { rows: ROUTES, api: api(approval), messages: COPY });
  await screen.findByTestId('field-values');
  // With no action and no delete, the page offers no menu at all.
  const more = screen.queryByRole('button', { name: /more actions/i });
  if (more === null) {
    shell.unmount();
    return [];
  }
  await shell.user.click(more);
  const items = await screen.findAllByRole('menuitem');
  shell.unmount();
  return items.map((item) => item.textContent ?? '').filter((label) => LABELS.includes(label));
}

const writesOf = (requests: readonly ApiRequest[]) =>
  requests.filter(
    (request) =>
      (request.method === 'POST' || request.method === 'PATCH') && !request.path.startsWith('/api/me/setting-values'),
  );

/**
 * The two looping tests render the record page once per action, about a second each locally; on
 * a loaded CI runner they pass the default 5 s and time out.
 */
const LOOP_TIMEOUT_MS = 30_000;

/**
 * The first record page of the file also loads its lazy chunks and the shared core, which on a
 * loaded CI runner takes longer than a query waits. Load them before any test is timed.
 */
beforeAll(async () => {
  const shell = renderShell(RECORD, { rows: ROUTES, api: api(NOTHING_PENDING), messages: COPY });
  await screen.findByTestId('field-values', {}, { timeout: LOOP_TIMEOUT_MS });
  shell.unmount();
}, LOOP_TIMEOUT_MS);

describe('approval actions (kn-dev spec p3/12 C2)', () => {
  it('each action is visible from meta.approval', async () => {
    expect(await actionLabels(NOTHING_PENDING)).toEqual(['Submit for approval']);
    expect(await actionLabels(PENDING)).toEqual(['Recall', 'Cancel approval']);
    const decided = { ...PENDING, pending: { ...PENDING.pending, assignment: undefined, recallable: false } };
    // Without an assignment the strip holds what is left.
    expect(await actionLabels(decided)).toEqual([]);
    const watcher = { ...decided, pending: { ...decided.pending, cancellable: false } };
    expect(await actionLabels(watcher)).toEqual([]);
    expect(await actionLabels(undefined)).toEqual([]);
  });

  it('a strip action is not in the menu too (kn-dev spec p8/36 R32)', async () => {
    const shell = renderShell(RECORD, { rows: ROUTES, api: api(PENDING), messages: COPY });
    const strip = await screen.findByTestId('record-approval');
    expect(strip).toHaveTextContent('Waiting for approval');
    expect(stripLabels()).toEqual(['Reject', 'Approve']);
    await shell.user.click(await screen.findByRole('button', { name: /more actions/i }));
    const items = (await screen.findAllByRole('menuitem')).map((item) => item.textContent);
    expect(items).not.toContain('Approve');
    expect(items).not.toContain('Reject');
    shell.unmount();
    const decided = { ...PENDING, pending: { ...PENDING.pending, assignment: undefined, recallable: false } };
    const other = renderShell(RECORD, { rows: ROUTES, api: api(decided), messages: COPY });
    await screen.findByTestId('record-approval');
    expect(stripLabels()).toEqual(['Cancel approval']);
    other.unmount();
  });

  const CASES = [
    {
      label: 'Submit for approval',
      approval: NOTHING_PENDING,
      route: 'POST /api/approval-requests',
      body: {
        data: {
          type: 'approval-requests',
          attributes: { comment: 'Please look' },
          relationships: { record: { data: { type: 'events', id: 'e1' } } },
        },
      },
      toast: 'Submitted for approval',
    },
    {
      label: 'Approve',
      approval: PENDING,
      route: 'PATCH /api/approval-assignments/a1',
      body: {
        data: { type: 'approval-assignments', id: 'a1', attributes: { status: 'APPROVED', comment: 'Please look' } },
      },
      toast: 'Approved',
    },
    {
      label: 'Reject',
      approval: PENDING,
      route: 'PATCH /api/approval-assignments/a1',
      body: {
        data: { type: 'approval-assignments', id: 'a1', attributes: { status: 'REJECTED', comment: 'Please look' } },
      },
      toast: 'Rejected',
    },
    {
      label: 'Recall',
      approval: PENDING,
      route: 'PATCH /api/approval-requests/r1',
      body: {
        data: {
          type: 'approval-requests',
          id: 'r1',
          attributes: { status: 'RECALLED', completionComment: 'Please look' },
        },
      },
      toast: 'Recalled',
    },
    {
      label: 'Cancel approval',
      approval: PENDING,
      route: 'PATCH /api/approval-requests/r1',
      body: {
        data: {
          type: 'approval-requests',
          id: 'r1',
          attributes: { status: 'CANCELLED', completionComment: 'Please look' },
        },
      },
      toast: 'Approval cancelled',
    },
  ] as const;

  it('each dialog sends its document', { timeout: LOOP_TIMEOUT_MS }, async () => {
    for (const { label, approval, route, body, toast } of CASES) {
      const shell = renderShell(RECORD, {
        rows: ROUTES,
        api: api(approval, { [route]: () => jsonApi(200, { data: body.data }) }),
        messages: COPY,
      });
      await pick(shell, label);
      const dialog = await screen.findByTestId('approval-dialog');
      if (label === 'Recall') {
        expect(dialog).toHaveTextContent('Withdraw this record from approval?');
      }
      if (label === 'Cancel approval') {
        expect(dialog).toHaveTextContent('Cancel this approval request?');
      }
      const reads = shell.requests.filter((request) => request.path === '/api/events/e1').length;
      await shell.user.type(within(dialog).getByTestId('approval-comment'), 'Please look');
      await shell.user.click(within(dialog).getByTestId('approval-confirm'));
      // Toasts of an earlier render may still be in the shared toast store.
      expect((await screen.findAllByText(toast)).length).toBeGreaterThan(0);
      await waitFor(() => expect(screen.queryByTestId('approval-dialog')).not.toBeInTheDocument());
      const [write, ...more] = writesOf(shell.requests);
      expect(more).toEqual([]);
      expect(`${write?.method} ${write?.path}`).toBe(route);
      expect(write?.body).toEqual(body);
      // The record reloads, and its timeline with it.
      await waitFor(() =>
        expect(shell.requests.filter((request) => request.path === '/api/events/e1').length).toBeGreaterThan(reads),
      );
      shell.unmount();
    }
  });

  it('sends no comment when the user wrote none', async () => {
    const shell = renderShell(RECORD, {
      rows: ROUTES,
      api: api(PENDING, { 'PATCH /api/approval-assignments/a1': () => jsonApi(200, { data: null }) }),
      messages: COPY,
    });
    await pick(shell, 'Approve');
    const dialog = await screen.findByTestId('approval-dialog');
    await shell.user.type(within(dialog).getByTestId('approval-comment'), '   ');
    await shell.user.click(within(dialog).getByTestId('approval-confirm'));
    await screen.findAllByText('Approved');
    expect(writesOf(shell.requests)[0]?.body).toEqual({
      data: { type: 'approval-assignments', id: 'a1', attributes: { status: 'APPROVED' } },
    });
  });

  const refusal = (status: number, code: string, meta?: object) => () =>
    jsonApi(status, {
      errors: [{ status: String(status), code, detail: `detail of ${code}`, ...(meta === undefined ? {} : { meta }) }],
    });

  it('each refusal shows its message and keeps the comment', { timeout: LOOP_TIMEOUT_MS }, async () => {
    const REFUSALS = [
      {
        label: 'Submit for approval',
        approval: NOTHING_PENDING,
        route: 'POST /api/approval-requests',
        answer: refusal(422, 'APPROVAL_NOT_APPLICABLE'),
        message: 'No approval process applies to this record.',
        reloads: false,
      },
      {
        label: 'Submit for approval',
        approval: NOTHING_PENDING,
        route: 'POST /api/approval-requests',
        answer: refusal(422, 'APPROVER_UNAVAILABLE', { step: 'Finance' }),
        message: 'No approver is available for step Finance.',
        reloads: false,
      },
      {
        label: 'Submit for approval',
        approval: NOTHING_PENDING,
        route: 'POST /api/approval-requests',
        answer: refusal(409, 'APPROVAL_PENDING'),
        message: 'This approval changed. Reload to see it.',
        reloads: true,
      },
      {
        label: 'Approve',
        approval: PENDING,
        route: 'PATCH /api/approval-assignments/a1',
        answer: refusal(409, 'APPROVAL_NOT_PENDING'),
        message: 'This approval changed. Reload to see it.',
        reloads: true,
      },
      {
        label: 'Approve',
        approval: PENDING,
        route: 'PATCH /api/approval-assignments/a1',
        answer: refusal(422, 'APPROVAL_OUTCOME_REFUSED'),
        message: "The record's rules refused this outcome.",
        reloads: false,
      },
      {
        label: 'Reject',
        approval: PENDING,
        route: 'PATCH /api/approval-assignments/a1',
        answer: refusal(400, 'VALIDATION_FAILED'),
        message: 'detail of VALIDATION_FAILED',
        reloads: false,
      },
    ] as const;
    for (const { label, approval, route, answer, message, reloads } of REFUSALS) {
      const shell = renderShell(RECORD, { rows: ROUTES, api: api(approval, { [route]: answer }), messages: COPY });
      await pick(shell, label);
      const dialog = await screen.findByTestId('approval-dialog');
      await shell.user.type(within(dialog).getByTestId('approval-comment'), 'Kept');
      const reads = shell.requests.filter((request) => request.path === '/api/events/e1').length;
      await shell.user.click(within(dialog).getByTestId('approval-confirm'));
      expect(await within(dialog).findByTestId('approval-error')).toHaveTextContent(message);
      expect(within(dialog).getByTestId('approval-comment')).toHaveValue('Kept');
      expect(within(dialog).getByTestId('approval-confirm')).toBeEnabled();
      if (reloads) {
        await waitFor(() =>
          expect(shell.requests.filter((request) => request.path === '/api/events/e1').length).toBeGreaterThan(reads),
        );
      }
      shell.unmount();
    }
  });
});
