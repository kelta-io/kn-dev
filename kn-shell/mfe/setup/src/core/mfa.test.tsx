// kn-dev spec p5/05 C13: the two-factor authentication record action's dialog.
import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { StrictMode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { answer, renderWithShell } from '../../../../src/testing/shell.tsx';
import { userMfaAction } from './actions.ts';
import { factorOf, UserMfaDialog } from './mfa.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const FACTOR = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1c';
const USER: JsonApiResource = { type: 'users', id: ID, attributes: {}, links: { self: `/acme-co/api/users/${ID}` } };
const factor = (attributes: Record<string, unknown> = {}) => ({
  type: 'mfa-factors',
  id: FACTOR,
  attributes: {
    kind: 'totp',
    enrolledAt: '2030-01-01T10:00:00Z',
    lastUsedAt: '2030-01-02T10:00:00Z',
    recoveryCodesLeft: 7,
    lockedUntil: null,
    ...attributes,
  },
});
const listed = (...data: unknown[]) => answer(200, { data });

function open(issuer: NonNullable<NonNullable<Parameters<typeof renderWithShell>[1]>['issuer']>) {
  return renderWithShell(
    <StrictMode>
      <UserMfaDialog collection="users" record={USER} close={vi.fn()} />
    </StrictMode>,
    { issuer },
  );
}

describe('the two-factor authentication action', () => {
  it('reads the factor of the user and shows its state', async () => {
    const listMfaFactors = vi.fn(async () => listed(factor()));
    open({ listMfaFactors });
    expect(screen.getByTestId('user-mfa-loading')).toBeInTheDocument();
    const status = await screen.findByTestId('user-mfa-status');
    expect(status).toHaveTextContent('Set up on');
    expect(status).toHaveTextContent('Last used');
    expect(status).toHaveTextContent('7 recovery codes left');
    expect(status).not.toHaveTextContent('Locked until');
    expect(listMfaFactors).toHaveBeenCalledWith(ID);
  });

  it('shows a lockout that has not ended and a factor never used', async () => {
    open({
      listMfaFactors: vi.fn(async () =>
        listed(factor({ lastUsedAt: null, recoveryCodesLeft: 1, lockedUntil: '2999-01-01T00:00:00Z' })),
      ),
    });
    const status = await screen.findByTestId('user-mfa-status');
    expect(status).toHaveTextContent('Not used yet');
    expect(status).toHaveTextContent('1 recovery code left');
    expect(status).toHaveTextContent('Locked until');
  });

  it('says when no factor is set up, and offers no reset', async () => {
    open({ listMfaFactors: vi.fn(async () => listed()) });
    expect(await screen.findByTestId('user-mfa-status')).toHaveTextContent('Two-factor authentication is not set up.');
    expect(screen.queryByTestId('user-mfa-reset')).not.toBeInTheDocument();
  });

  it('shows a read that failed with its request id', async () => {
    open({
      listMfaFactors: vi.fn(async () => answer(403, { errors: [{ code: 'FORBIDDEN', detail: 'No.' }] }, 'request-3')),
    });
    const error = await screen.findByTestId('user-mfa-read-error');
    expect(error).toHaveTextContent('The status could not be read');
    expect(error).toHaveTextContent('request-3');
    expect(screen.queryByTestId('user-mfa-reset')).not.toBeInTheDocument();
  });

  it('states the effect, sends nothing before the confirm, and cancels', async () => {
    const resetMfaFactor = vi.fn(async () => answer(204));
    const { user } = open({ listMfaFactors: vi.fn(async () => listed(factor())), resetMfaFactor });
    await user.click(await screen.findByTestId('user-mfa-reset'));
    expect(screen.getByTestId('user-mfa-effect')).toHaveTextContent('every session of the user ends');
    expect(resetMfaFactor).not.toHaveBeenCalled();
    await user.click(screen.getByTestId('user-mfa-close'));
    expect(screen.queryByTestId('user-mfa-effect')).not.toBeInTheDocument();
    expect(resetMfaFactor).not.toHaveBeenCalled();
  });

  it('disables the confirm while pending, sends one reset, then offers the password reset', async () => {
    let resolve: (value: ReturnType<typeof answer>) => void = () => {};
    const resetMfaFactor = vi.fn(
      () =>
        new Promise<ReturnType<typeof answer>>((done) => {
          resolve = done;
        }),
    );
    const resetUserPassword = vi.fn(async () =>
      answer(202, {
        data: {
          type: 'admin-password-resets',
          id: ID,
          attributes: { state: 'PENDING', expiresAt: '2030-01-01T00:00:00Z' },
        },
      }),
    );
    const { user } = open({ listMfaFactors: vi.fn(async () => listed(factor())), resetMfaFactor, resetUserPassword });
    await user.click(await screen.findByTestId('user-mfa-reset'));
    await user.dblClick(screen.getByTestId('user-mfa-reset'));
    expect(screen.getByTestId('user-mfa-reset')).toBeDisabled();
    expect(resetMfaFactor).toHaveBeenCalledExactlyOnceWith(FACTOR);
    resolve(answer(204));
    expect(await screen.findByTestId('user-mfa-outcome')).toHaveTextContent('Two-factor authentication was reset.');
    expect(screen.queryByTestId('user-mfa-reset')).not.toBeInTheDocument();
    expect(resetUserPassword).not.toHaveBeenCalled();
    await user.click(screen.getByTestId('user-mfa-reset-password'));
    expect(await screen.findByTestId('user-mfa-password-queued')).toHaveTextContent('Password reset queued.');
    expect(resetUserPassword).toHaveBeenCalledExactlyOnceWith(ID);
  });

  it('offers a fresh sign-in on REAUTHENTICATION_REQUIRED', async () => {
    const resetMfaFactor = vi.fn(async () =>
      answer(403, { errors: [{ code: 'REAUTHENTICATION_REQUIRED', meta: { maxAuthAge: 300 } }] }),
    );
    const { user, reauthenticate } = open({ listMfaFactors: vi.fn(async () => listed(factor())), resetMfaFactor });
    await user.click(await screen.findByTestId('user-mfa-reset'));
    await user.click(screen.getByTestId('user-mfa-reset'));
    expect(await screen.findByTestId('user-mfa-reauthenticate')).toHaveTextContent(
      'Sign in again to reset two-factor authentication.',
    );
    expect(screen.queryByTestId('error-message')).not.toBeInTheDocument();
    await user.click(screen.getByTestId('user-mfa-sign-in'));
    expect(reauthenticate).toHaveBeenCalledOnce();
  });

  it("shows another refusal's detail and the request id", async () => {
    const resetMfaFactor = vi.fn(async () =>
      answer(404, { errors: [{ code: 'NOT_FOUND', detail: 'No such factor.' }] }, 'request-9'),
    );
    const { user } = open({ listMfaFactors: vi.fn(async () => listed(factor())), resetMfaFactor });
    await user.click(await screen.findByTestId('user-mfa-reset'));
    await user.click(screen.getByTestId('user-mfa-reset'));
    await waitFor(() => expect(screen.getByTestId('error-message')).toHaveTextContent('Reset refused'));
    expect(screen.getByTestId('error-message')).toHaveTextContent('No such factor.');
    expect(screen.getByTestId('error-message')).toHaveTextContent('request-9');
    expect(screen.queryByTestId('user-mfa-outcome')).not.toBeInTheDocument();
  });

  it('refuses a list that is not one mfa-factors resource', () => {
    expect(factorOf(listed(factor(), factor()))).toBeUndefined();
    expect(factorOf(listed({ ...factor(), type: 'users' }))).toBeUndefined();
    expect(factorOf(listed(factor({ recoveryCodesLeft: -1 })))).toBeUndefined();
    expect(factorOf(listed(factor({ enrolledAt: '' })))).toBeUndefined();
    expect(factorOf(listed())).toBeNull();
    expect(factorOf(listed(factor()))?.id).toBe(FACTOR);
  });

  it('is offered to MANAGE_USERS holders only', () => {
    for (const held of [true, false]) {
      expect(
        userMfaAction.visible?.({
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
