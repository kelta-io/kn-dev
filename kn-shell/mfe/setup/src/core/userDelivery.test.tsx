import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { StrictMode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { answer, renderWithShell } from '../../../../src/testing/shell.tsx';
import { userInvitationAction, userPasswordResetAction } from './actions.ts';
import { queuedDelivery, UserInvitationDialog, UserPasswordResetDialog } from './userDelivery.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const USER: JsonApiResource = { type: 'users', id: ID, attributes: {}, links: { self: `/acme-co/api/users/${ID}` } };
const pending = (type = 'user-invitations') =>
  answer(202, { data: { type, id: ID, attributes: { state: 'PENDING', expiresAt: '2030-01-01T00:00:00Z' } } });

describe('user delivery actions', () => {
  it('does not issue on mount or cancel, and reset explains session effects', async () => {
    const resetUserPassword = vi.fn(async () => pending('admin-password-resets'));
    const close = vi.fn();
    const { user } = renderWithShell(
      <StrictMode>
        <UserPasswordResetDialog collection="users" record={USER} close={close} />
      </StrictMode>,
      { issuer: { resetUserPassword } },
    );
    expect(screen.getByTestId('user-reset-dialog')).toHaveTextContent('Signs this user out of all sessions');
    expect(screen.getByTestId('user-reset-dialog')).toHaveTextContent('Personal access tokens remain active');
    expect(resetUserPassword).not.toHaveBeenCalled();
    await user.click(screen.getByRole('button', { name: 'Cancel' }));
    expect(close).toHaveBeenCalledOnce();
    expect(resetUserPassword).not.toHaveBeenCalled();
  });
  it('submits exactly one invitation and describes202 as queued, not delivered', async () => {
    const inviteUser = vi.fn(async () => pending());
    const { user } = renderWithShell(
      <StrictMode>
        <UserInvitationDialog collection="users" record={USER} close={vi.fn()} />
      </StrictMode>,
      { issuer: { inviteUser } },
    );
    expect(inviteUser).not.toHaveBeenCalled();
    await user.dblClick(screen.getByTestId('user-delivery-confirm'));
    expect(inviteUser).toHaveBeenCalledExactlyOnceWith(ID);
    expect(await screen.findByRole('status')).toHaveTextContent('Request queued. Email delivery is not yet confirmed.');
    expect(screen.queryByTestId('user-delivery-confirm')).not.toBeInTheDocument();
  });
  it('reset requires the explicit confirm and never exposes arbitrary service errors or URLs', async () => {
    const resetUserPassword = vi.fn(async () =>
      answer(503, { errors: [{ detail: 'https://example.test/claim#private-secret' }] }, 'request-17'),
    );
    const { user, storage } = renderWithShell(
      <UserPasswordResetDialog collection="users" record={USER} close={vi.fn()} />,
      { issuer: { resetUserPassword } },
    );
    await user.click(screen.getByRole('button', { name: 'Confirm reset' }));
    await waitFor(() => expect(screen.getByTestId('error-message')).toHaveTextContent('Request not confirmed'));
    expect(resetUserPassword).toHaveBeenCalledExactlyOnceWith(ID);
    expect(screen.getByTestId('error-message')).toHaveTextContent('request-17');
    expect(document.body).not.toHaveTextContent('private-secret');
    expect(storage.length).toBe(0);
    expect(screen.queryByTestId('user-delivery-confirm')).not.toBeInTheDocument();
  });
  it('shows a safe actionable credential conflict without echoing service detail', async () => {
    const { user } = renderWithShell(<UserInvitationDialog collection="users" record={USER} close={vi.fn()} />, {
      issuer: {
        inviteUser: vi.fn(async () => answer(409, { errors: [{ code: 'CREDENTIAL_EXISTS', detail: 'private' }] })),
      },
    });
    await user.click(screen.getByTestId('user-delivery-confirm'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent('Use Reset password instead.');
    expect(document.body).not.toHaveTextContent('private');
  });
  it('requires MANAGE_USERS instead of view-all or modify-all data grants', () => {
    for (const action of [userInvitationAction, userPasswordResetAction]) {
      for (const held of [true, false])
        expect(
          action.visible?.({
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
  it('only accepts the exactpending receipt with a valid identity and expiry', () => {
    expect(queuedDelivery(pending(), 'user-invitations')).toBe(true);
    for (const invalid of [
      answer(200, pending().body),
      pending('admin-password-resets'),
      answer(202, {
        data: { type: 'user-invitations', id: ID, attributes: { state: 'SENT', expiresAt: '2030-01-01T00:00:00Z' } },
      }),
      answer(202, { data: { type: 'user-invitations', id: ID, attributes: { state: 'PENDING', expiresAt: 'never' } } }),
      answer(202, { ...(pending().body as object), errors: [] }),
    ])
      expect(queuedDelivery(invalid, 'user-invitations')).toBe(false);
  });
});

it('rejects secret-bearing or malformed receipts instead of reporting queued', () => {
  for (const expiresAt of [
    '2030-01-01Z',
    '2030-02-30T00:00:00Z',
    '2030-01-01T24:00:00Z',
    '2030-01-01T00:60:00Z',
    '2030-01-01T00:00:00+00:00',
  ]) {
    expect(
      queuedDelivery(
        answer(202, { data: { type: 'user-invitations', id: ID, attributes: { state: 'PENDING', expiresAt } } }),
        'user-invitations',
      ),
    ).toBe(false);
  }
  for (const field of ['url', 'token', 'recipient']) {
    expect(
      queuedDelivery(
        answer(202, {
          data: {
            type: 'user-invitations',
            id: ID,
            attributes: { state: 'PENDING', expiresAt: '2030-01-01T00:00:00Z', [field]: 'private' },
          },
        }),
        'user-invitations',
      ),
    ).toBe(false);
  }
  expect(
    queuedDelivery(
      answer(202, {
        data: {
          type: 'user-invitations',
          id: ID,
          attributes: { state: 'PENDING', expiresAt: '2032-02-29T00:00:00.123456Z' },
        },
      }),
      'user-invitations',
    ),
  ).toBe(true);
});
