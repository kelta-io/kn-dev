import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { type ApiRequest, jsonApi } from '../../../../../../src/testing/shell.tsx';
import { deadLetterDiscardAction, deadLetterReplayAction } from '../../../core/actions.ts';
import { renderPart } from '../../../testing.tsx';
import { ancestorRoute, DeadLetterDiscardDialog, DeadLetterReplayDialog } from './deadLetters.tsx';
import { errorDocument, INSTALL_ID, MODULE_ADMIN, MODULE_READER, MODULE_ROWS } from './fixtures.ts';

const LETTER_ID = '0193f6d4-0000-7000-8000-0000000000d1';
const EVENT_ID = '0193f6d4-0000-7000-8000-0000000000e1';

const letter = {
  type: 'tenant-module-dead-letters',
  id: LETTER_ID,
  attributes: {
    subscription: 'changes',
    eventType: 'record.created',
    eventId: EVENT_ID,
    deliveries: 5,
    lastError: 'MODULE_ERROR',
    createdAt: '2026-11-13T00:00:00Z',
  },
  relationships: { tenantModule: { data: { type: 'tenant-modules', id: INSTALL_ID } } },
  links: { self: `/api/tenant-module-dead-letters/${LETTER_ID}` },
};

function setup(
  Dialog: typeof DeadLetterReplayDialog,
  api: Record<string, (request: ApiRequest) => Response>,
  close = vi.fn(),
) {
  const view = renderPart(<Dialog collection="tenant-module-dead-letters" record={letter} close={close} />, {
    rows: MODULE_ROWS,
    system: MODULE_ADMIN,
    api,
  });
  return { ...view, close };
}

describe('the dead letter actions (kn-dev spec p4/09 C16)', () => {
  it('replay confirms with the event and keeps the row on MODULE_NOT_ACTIVE', async () => {
    const answers = [
      () => jsonApi(409, errorDocument(409, 'MODULE_NOT_ACTIVE', 'The module is not active')),
      () =>
        jsonApi(201, {
          data: {
            type: 'tenant-module-dead-letter-replays',
            id: '0193f6d4-0000-7000-8000-0000000000f1',
            attributes: { deliveryId: '0193f6d4-0000-7000-8000-0000000000f2' },
          },
        }),
    ];
    const view = setup(DeadLetterReplayDialog, {
      'POST /api/tenant-module-dead-letter-replays': () => (answers.shift() as () => Response)(),
    });
    expect(await screen.findByTestId('confirm-dialog-target')).toHaveTextContent(`record.created ${EVENT_ID}`);
    expect(view.requests.some((request) => request.method === 'POST')).toBe(false);
    await view.user.click(screen.getByTestId('dead-letter-replay-confirm'));
    expect(await screen.findByTestId('dead-letter-replay-error')).toHaveTextContent(
      'The module must be active before a dead letter can be replayed.',
    );
    // Nothing was deleted and the dialog stays on the letter.
    expect(view.close).not.toHaveBeenCalled();
    expect(view.requests.some((request) => request.method === 'DELETE')).toBe(false);
    await view.user.click(screen.getByTestId('dead-letter-replay-confirm'));
    await waitFor(() => expect(view.close).toHaveBeenCalled());
    const posts = view.requests.filter((request) => request.method === 'POST');
    expect(posts).toHaveLength(2);
    expect(posts[1]?.body).toEqual({
      data: {
        type: 'tenant-module-dead-letter-replays',
        relationships: { deadLetter: { data: { type: 'tenant-module-dead-letters', id: LETTER_ID } } },
      },
    });
  });

  it('discard confirms', async () => {
    const view = setup(DeadLetterDiscardDialog, {
      [`DELETE /api/tenant-module-dead-letters/${LETTER_ID}`]: () => jsonApi(204),
    });
    expect(await screen.findByTestId('confirm-dialog-target')).toHaveTextContent(`record.created ${EVENT_ID}`);
    expect(view.requests.some((request) => request.method === 'DELETE')).toBe(false);
    await view.user.click(screen.getByTestId('dead-letter-discard-confirm'));
    await waitFor(() => expect(view.close).toHaveBeenCalled());
    expect(view.requests.filter((request) => request.method === 'DELETE')).toHaveLength(1);
  });

  it("both return to the install's page and need MANAGE_MODULES", () => {
    const rows = MODULE_ROWS.map((row) => ({ name: row.name, path: row.path }));
    const here = { path: '/setup/modules/:id/dead-letters/:letter' };
    expect(ancestorRoute([...rows, { name: 'here', path: here.path }], here, 2)).toBe('test.modules.detail');
    expect(ancestorRoute(rows, undefined, 2)).toBeUndefined();
    expect(ancestorRoute(rows, { path: '/x' }, 2)).toBeUndefined();
    for (const action of [deadLetterReplayAction, deadLetterDiscardAction]) {
      const context = { collection: 'tenant-module-dead-letters', record: letter };
      const held = (systemPermissions: Record<string, boolean>) =>
        action.visible?.({
          ...context,
          permissions: { systemPermissions, objectPermissions: {}, fieldPermissions: {} },
        });
      expect(held(MODULE_ADMIN)).toBe(true);
      expect(held(MODULE_READER)).toBe(false);
    }
  });
});
