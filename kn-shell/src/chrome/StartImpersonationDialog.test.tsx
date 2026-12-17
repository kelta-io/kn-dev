import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { jsonApi, renderWithShell } from '../testing/shell.tsx';
import { StartImpersonationDialog } from './StartImpersonationDialog.tsx';

const REASON = 'Ticket 4411: the invoice list is empty';

describe('Act as a user (kn-dev spec p10/14 R39, R50)', () => {
  it('looks the user up by exact email and starts it read-only', async () => {
    const { user, startImpersonation: started } = renderWithShell(
      <StartImpersonationDialog open onOpenChange={() => undefined} />,
      {
        api: {
          'GET /api/users': () =>
            jsonApi(200, {
              data: [{ id: 'u-1', type: 'users', attributes: { email: 'ada@example.com', name: 'Ada' } }],
            }),
        },
      },
    );
    await user.type(screen.getByTestId('impersonation-email'), 'ada@example.com');
    await user.type(screen.getByTestId('impersonation-reason'), REASON);
    await user.click(screen.getByTestId('impersonation-open'));
    await waitFor(() => expect(started).toHaveBeenCalledTimes(1));
    expect(started).toHaveBeenCalledWith({ userId: 'u-1', reason: REASON, mode: 'read-only' }, 'Ada');
  });

  it('needs a reason of 10 characters', async () => {
    const { user } = renderWithShell(<StartImpersonationDialog open onOpenChange={() => undefined} />);
    await user.type(screen.getByTestId('impersonation-email'), 'ada@example.com');
    await user.type(screen.getByTestId('impersonation-reason'), 'short');
    expect(screen.getByTestId('impersonation-open')).toBeDisabled();
  });

  it('offers the write mode only to the holder of the write permission', () => {
    renderWithShell(<StartImpersonationDialog open onOpenChange={() => undefined} />, {
      system: { IMPERSONATE_USERS: true },
    });
    expect(screen.queryByTestId('impersonation-mode')).not.toBeInTheDocument();
  });
});
