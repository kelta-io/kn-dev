import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { sessionKey } from '../auth/keys.ts';
import { MemoryStorage, SLUG } from '../testing/fakes.ts';
import { answer, renderWithShell } from '../testing/shell.tsx';
import { ChangePassword } from './ChangePassword.tsx';

const CURRENT = 'old password value';
const NEW = 'a brand new passphrase';

async function fill(user: ReturnType<typeof renderWithShell>['user'], confirm = NEW): Promise<void> {
  await user.type(screen.getByLabelText(/^Current password/), CURRENT);
  await user.type(screen.getByLabelText(/^New password/), NEW);
  await user.type(screen.getByLabelText(/^Confirm new password/), confirm);
  await user.click(screen.getByTestId('password-save'));
}

describe('change password', () => {
  it('maps a wrong current password to its field', async () => {
    const changePassword = vi.fn(async () =>
      answer(400, {
        errors: [
          {
            status: '400',
            code: 'CURRENT_PASSWORD_INVALID',
            detail: 'The current password is not correct',
            source: { pointer: '/data/attributes/currentPassword' },
          },
        ],
      }),
    );
    const { user } = renderWithShell(<ChangePassword />, { issuer: { changePassword } });
    await fill(user);
    const current = screen.getByLabelText(/^Current password/);
    await waitFor(() => expect(current).toHaveAttribute('aria-invalid', 'true'));
    expect(current).toHaveAccessibleDescription('The current password is not correct');
    expect(screen.getByLabelText(/^New password/)).not.toHaveAttribute('aria-invalid');
    expect(changePassword).toHaveBeenCalledWith(CURRENT, NEW);
    expect(screen.queryByTestId('password-changed')).toBeNull();
  });

  it('maps a refused new password to its field, and anything else to the summary', async () => {
    const changePassword = vi.fn(async () =>
      answer(
        400,
        {
          errors: [
            { detail: 'Too short', source: { pointer: '/data/attributes/newPassword' } },
            { detail: 'Something else' },
          ],
        },
        'req-9',
      ),
    );
    const { user } = renderWithShell(<ChangePassword />, { issuer: { changePassword } });
    await fill(user);
    await waitFor(() => expect(screen.getByLabelText(/^New password/)).toHaveAccessibleDescription('Too short'));
    const summary = screen.getByTestId('error-message');
    expect(summary).toHaveTextContent('Something else');
    expect(summary).toHaveTextContent('req-9');
  });

  it('204 keeps the session', async () => {
    const storage = new MemoryStorage();
    storage.setItem(sessionKey(SLUG), '{"kept":true}');
    const changePassword = vi.fn(async () => answer(204));
    const { user, signOut, navigation } = renderWithShell(<ChangePassword />, {
      issuer: { changePassword },
      localStorage: storage,
    });
    await fill(user);
    expect(await screen.findByTestId('password-changed')).toHaveTextContent('Password changed');
    expect(signOut).not.toHaveBeenCalled();
    expect(navigation.moves).toEqual([]);
    expect(storage.getItem(sessionKey(SLUG))).toBe('{"kept":true}');
    // The passwords are not kept in the form.
    expect(screen.getByLabelText(/^Current password/)).toHaveValue('');
  });

  it('a confirmation that differs is refused before any call', async () => {
    const changePassword = vi.fn(async () => answer(204));
    const { user } = renderWithShell(<ChangePassword />, { issuer: { changePassword } });
    await fill(user, 'something different');
    expect(screen.getByLabelText(/^Confirm new password/)).toHaveAccessibleDescription('The passwords do not match.');
    expect(changePassword).not.toHaveBeenCalled();
  });
});
