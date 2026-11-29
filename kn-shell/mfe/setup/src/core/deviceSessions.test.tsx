import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { StrictMode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { answer, renderWithShell } from '../../../../src/testing/shell.tsx';
import { UserSessionsDialog, UserSignOutEverywhereDialog } from './deviceSessions.tsx';

const ID = '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a';
const USER: JsonApiResource = { type: 'users', id: ID, attributes: {}, links: { self: `/acme-co/api/users/${ID}` } };
const session = (id: string, clientName: string) => ({
  type: 'device-sessions',
  id,
  attributes: {
    clientId: 'kelta-native',
    clientName,
    userAgent: 'Kelta/1.0 (iPhone; iOS 26)',
    createdAt: '2030-01-01T10:00:00Z',
    lastUsedAt: '2030-01-02T10:00:00Z',
    current: false,
  },
});
type Issuer = NonNullable<NonNullable<Parameters<typeof renderWithShell>[1]>['issuer']>;

function open(Dialog: typeof UserSessionsDialog, issuer: Issuer) {
  return renderWithShell(
    <StrictMode>
      <Dialog collection="users" record={USER} close={vi.fn()} />
    </StrictMode>,
    { issuer },
  );
}

describe('the sessions action (kn-dev spec p8/03 R50)', () => {
  it("lists the user's sessions over every page and signs one out only after the confirm", async () => {
    let rows = [session('s1', 'Kelta')];
    const listDeviceSessions = vi.fn(async (_user: string | undefined, after: string | undefined) =>
      after === undefined
        ? answer(200, { data: rows, links: { next: 'https://id.example/acme-co/device-sessions?page[after]=c1' } })
        : answer(200, { data: [session('s2', 'Kelta CLI')], links: {} }),
    );
    const deleteDeviceSession = vi.fn(async () => {
      rows = [];
      return answer(204);
    });
    const { user } = open(UserSessionsDialog, { listDeviceSessions, deleteDeviceSession });
    expect(await screen.findByTestId('user-session-s1')).toHaveTextContent('Kelta/1.0 (iPhone; iOS 26)');
    expect(screen.getByTestId('user-session-s2')).toHaveTextContent('Kelta CLI');
    expect(listDeviceSessions).toHaveBeenCalledWith(ID, undefined);
    expect(listDeviceSessions).toHaveBeenCalledWith(ID, 'c1');
    await user.click(screen.getByTestId('user-session-sign-out-s1'));
    expect(screen.getByTestId('user-sessions-effect')).toHaveTextContent('Kelta is signed out at once');
    expect(deleteDeviceSession).not.toHaveBeenCalled();
    await user.click(screen.getByTestId('user-sessions-confirm'));
    await waitFor(() => expect(deleteDeviceSession).toHaveBeenCalledExactlyOnceWith('s1'));
    await waitFor(() => expect(screen.queryByTestId('user-session-s1')).toBeNull());
  });

  it("shows the issuer's refusal", async () => {
    const refused = answer(404, { errors: [{ status: '404', detail: 'No such user' }] }, 'req-4');
    open(UserSessionsDialog, { listDeviceSessions: vi.fn(async () => refused) });
    const error = await screen.findByTestId('user-sessions-read-error');
    expect(error).toHaveTextContent('No such user');
    expect(error).toHaveTextContent('req-4');
  });
});

describe('the sign out everywhere action (kn-dev spec p8/03 R50)', () => {
  it('sends one command after the confirm and shows the count', async () => {
    const signOutEverywhere = vi.fn(async () =>
      answer(201, {
        data: { type: 'user-sign-outs', id: 'x', attributes: { userId: ID, grantsRevoked: 3, sessionsEnded: 1 } },
      }),
    );
    const { user } = open(UserSignOutEverywhereDialog, { signOutEverywhere });
    expect(signOutEverywhere).not.toHaveBeenCalled();
    await user.dblClick(await screen.findByTestId('user-sign-out-everywhere-confirm'));
    expect(await screen.findByTestId('user-sign-out-everywhere-outcome')).toHaveTextContent(
      'Signed out of 3 sessions.',
    );
    expect(signOutEverywhere).toHaveBeenCalledExactlyOnceWith(ID, false);
  });
});
