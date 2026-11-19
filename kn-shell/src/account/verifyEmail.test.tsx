import { screen } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { answer, jsonApi, renderWithShell, USER_ID } from '../testing/shell.tsx';
import { ChangePassword } from './ChangePassword.tsx';
import { VerifyEmail } from './VerifyEmail.tsx';

const me = (emailVerifiedAt: string | null) => () =>
  jsonApi(200, {
    data: { type: 'principals', id: USER_ID, attributes: { email: 'ada@example.com', emailVerifiedAt } },
  });

describe('the account email row (kn-dev spec p5/03)', () => {
  it('shows the status and sends a verification', async () => {
    const requestEmailVerification = vi.fn(async () =>
      answer(202, { data: { type: 'email-verifications', id: 'i-1', attributes: { state: 'PENDING' } } }),
    );
    const { user } = renderWithShell(<ChangePassword />, {
      api: { 'GET /api/me': me(null) },
      issuer: { requestEmailVerification },
    });
    expect(await screen.findByTestId('account-email-address')).toHaveTextContent('ada@example.com');
    expect(screen.getByTestId('account-email-status')).toHaveTextContent('Not verified');
    await user.click(screen.getByTestId('account-email-send-verification'));
    expect(await screen.findByTestId('account-email-sent')).toHaveTextContent('Check your inbox');
    expect(requestEmailVerification).toHaveBeenCalledWith(USER_ID);
    expect(screen.queryByTestId('account-email-send-verification')).toBeNull();
  });

  it('a verified email has no button', async () => {
    const requestEmailVerification = vi.fn(async () => answer(202));
    renderWithShell(<VerifyEmail />, {
      api: { 'GET /api/me': me('2030-01-01T00:00:00Z') },
      issuer: { requestEmailVerification },
    });
    expect(await screen.findByTestId('account-email-status')).toHaveTextContent('Verified');
    expect(screen.getByTestId('account-email-status')).not.toHaveTextContent('Not verified');
    expect(screen.queryByTestId('account-email-send-verification')).toBeNull();
    expect(requestEmailVerification).not.toHaveBeenCalled();
  });

  it.each([
    [429, 'TOO_MANY_ATTEMPTS', 'Too many verification emails. Try again later.'],
    [409, 'EMAIL_ALREADY_VERIFIED', 'This email address is already verified.'],
  ])('a %i refusal shows its detail', async (status, code, detail) => {
    const requestEmailVerification = vi.fn(async () =>
      answer(status, { errors: [{ status: `${status}`, code, detail }] }),
    );
    const { user } = renderWithShell(<VerifyEmail />, {
      api: { 'GET /api/me': me(null) },
      issuer: { requestEmailVerification },
    });
    await user.click(await screen.findByTestId('account-email-send-verification'));
    expect(await screen.findByTestId('account-email-refused')).toHaveTextContent(detail);
    expect(screen.queryByTestId('account-email-sent')).toBeNull();
  });
});
