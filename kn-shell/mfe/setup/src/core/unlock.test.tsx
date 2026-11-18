// kn-dev spec p5/04 C12: the Unlock record action's dialog.
import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { StrictMode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { answer, renderWithShell } from '../../../../src/testing/shell.tsx';
import { userUnlockAction } from './actions.ts';
import { UserUnlockDialog } from './unlock.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const USER: JsonApiResource = { type: 'users', id: ID, attributes: {}, links: { self: `/acme-co/api/users/${ID}` } };
const unlocked = (wasLocked: boolean) =>
  answer(201, {
    data: {
      type: 'account-unlocks',
      id: '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1b',
      attributes: { userId: ID, wasLocked, unlockedAt: '2030-01-01T00:00:00Z' },
    },
  });

describe('the unlock action', () => {
  it('states the effect and sends nothing before the confirm', async () => {
    const unlockUser = vi.fn(async () => unlocked(true));
    const close = vi.fn();
    const { user } = renderWithShell(
      <StrictMode>
        <UserUnlockDialog collection="users" record={USER} close={close} />
      </StrictMode>,
      { issuer: { unlockUser } },
    );
    expect(screen.getByTestId('user-unlock-dialog')).toHaveTextContent(
      "Clears the failed sign-in count and ends a lockout. The user's password is not changed.",
    );
    expect(unlockUser).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(close).toHaveBeenCalledOnce();
    expect(unlockUser).not.toHaveBeenCalled();
  });

  it('disables the one confirm while pending and sends one unlock', async () => {
    let resolve: (value: ReturnType<typeof unlocked>) => void = () => {};
    const unlockUser = vi.fn(
      () =>
        new Promise<ReturnType<typeof unlocked>>((done) => {
          resolve = done;
        }),
    );
    const { user } = renderWithShell(<UserUnlockDialog collection="users" record={USER} close={vi.fn()} />, {
      issuer: { unlockUser },
    });
    await user.dblClick(screen.getByTestId('user-unlock-confirm'));
    expect(screen.getByTestId('user-unlock-confirm')).toBeDisabled();
    expect(screen.getByTestId('user-unlock-confirm')).toHaveTextContent('Unlocking…');
    expect(unlockUser).toHaveBeenCalledExactlyOnceWith(ID);
    resolve(unlocked(true));
    expect(await screen.findByRole('status')).toHaveTextContent('Unlocked.');
    expect(screen.queryByTestId('user-unlock-confirm')).not.toBeInTheDocument();
  });

  it('says so when the account was not locked', async () => {
    const unlockUser = vi.fn(async () => unlocked(false));
    const { user } = renderWithShell(<UserUnlockDialog collection="users" record={USER} close={vi.fn()} />, {
      issuer: { unlockUser },
    });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    expect(await screen.findByRole('status')).toHaveTextContent('The account was not locked. Nothing was changed.');
    expect(screen.getByRole('status')).not.toHaveTextContent('Unlocked.');
  });

  it("shows a refusal's detail and the request id", async () => {
    const unlockUser = vi.fn(async () =>
      answer(409, { errors: [{ code: 'CREDENTIAL_MISSING', detail: 'The user has no password.' }] }, 'request-9'),
    );
    const { user } = renderWithShell(<UserUnlockDialog collection="users" record={USER} close={vi.fn()} />, {
      issuer: { unlockUser },
    });
    await user.click(screen.getByRole('button', { name: 'Unlock' }));
    await waitFor(() => expect(screen.getByTestId('error-message')).toHaveTextContent('Unlock refused'));
    expect(screen.getByTestId('error-message')).toHaveTextContent('The user has no password.');
    expect(screen.getByTestId('error-message')).toHaveTextContent('request-9');
    expect(screen.queryByRole('status')).not.toBeInTheDocument();
    expect(screen.queryByTestId('user-unlock-confirm')).not.toBeInTheDocument();
  });

  it('is offered to MANAGE_USERS holders only', () => {
    for (const held of [true, false]) {
      expect(
        userUnlockAction.visible?.({
          collection: 'users',
          record: USER,
          permissions: {
            systemPermissions: { MANAGE_USERS: held, VIEW_ALL_DATA: true, MODIFY_ALL_DATA: true },
            objectPermissions: {},
            fieldPermissions: {},
          },
        }),
      ).toBe(held);
    }
  });
});
