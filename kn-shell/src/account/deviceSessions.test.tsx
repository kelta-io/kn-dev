import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { answer, renderShell, renderWithShell } from '../testing/shell.tsx';
import { DeviceSessions, describePlatform, normalizeUserCode, toDeviceSession } from './DeviceSessions.tsx';

const IPHONE = 'Kelta/1.0 (iPhone; iOS 26.1)';
const CHROME =
  'Mozilla/5.0 (Macintosh; Intel Mac OS X 10_15_7) AppleWebKit/537.36 (KHTML, like Gecko) Chrome/140.0 Safari/537.36';

const session = (id: string, clientName: string, userAgent: string | null, current = false) => ({
  type: 'device-sessions',
  id,
  attributes: {
    clientId: clientName.toLowerCase(),
    clientName,
    userAgent,
    createdAt: '2026-11-01T10:00:00Z',
    lastUsedAt: '2026-11-20T10:00:00Z',
    expiresAt: '2026-12-01T10:00:00Z',
    current,
  },
});

const page = (rows: unknown[], next: string | null = null) =>
  answer(200, { data: rows, links: { self: 'x', first: 'x', next } });

describe('shell.device-sessions (kn-dev spec p8/03 R48)', () => {
  it('lists, signs out a row, signs out everywhere else', async () => {
    let rows = [session('s1', 'Kelta', IPHONE), session('s2', 'Kelta platform', CHROME, true)];
    const listDeviceSessions = vi.fn(async () => page(rows));
    const deleteDeviceSession = vi.fn(async () => {
      rows = rows.filter((r) => r.id !== 's1');
      return answer(204);
    });
    const { user, signOut } = renderWithShell(<DeviceSessions />, {
      issuer: { listDeviceSessions, deleteDeviceSession },
    });
    const phone = await screen.findByTestId('device-session-row-s1');
    expect(phone).toHaveTextContent('Kelta on iOS');
    expect(within(phone).getByTestId('device-session-platform-s1')).toHaveAttribute('title', IPHONE);
    expect(screen.getByTestId('device-session-row-s2')).toHaveTextContent('Chrome on macOS');
    expect(screen.getByTestId('device-session-current-s2')).toHaveTextContent('This device');
    expect(screen.queryByTestId('device-session-current-s1')).toBeNull();
    expect(listDeviceSessions).toHaveBeenCalledWith(undefined, undefined);

    await user.click(screen.getByTestId('device-session-sign-out-s1'));
    const dialog = await screen.findByRole('alertdialog');
    expect(deleteDeviceSession).not.toHaveBeenCalled();
    await user.click(within(dialog).getByTestId('device-session-sign-out-confirm'));
    await waitFor(() => expect(deleteDeviceSession).toHaveBeenCalledExactlyOnceWith('s1'));
    await waitFor(() => expect(screen.queryByTestId('device-session-row-s1')).toBeNull());
    expect(signOut).not.toHaveBeenCalled();

    // Only this device is left: there is nowhere else to sign out of.
    expect(screen.queryByTestId('device-sessions-everywhere')).toBeNull();
  });

  it('signs out everywhere else for the caller only', async () => {
    const rows = [session('s1', 'Kelta', IPHONE), session('s2', 'Kelta platform', CHROME, true)];
    const signOutEverywhere = vi.fn(async () =>
      answer(201, { data: { type: 'user-sign-outs', id: 'x', attributes: { grantsRevoked: 1, sessionsEnded: 0 } } }),
    );
    const { user, shell, signOut } = renderWithShell(<DeviceSessions />, {
      issuer: { listDeviceSessions: vi.fn(async () => page(rows)), signOutEverywhere },
    });
    await user.click(await screen.findByTestId('device-sessions-everywhere'));
    const dialog = await screen.findByRole('alertdialog');
    await user.click(within(dialog).getByTestId('device-sessions-everywhere-confirm'));
    await waitFor(() => expect(signOutEverywhere).toHaveBeenCalledExactlyOnceWith(shell.principal.userId, false));
    expect(signOut).not.toHaveBeenCalled();
  });

  it('current row signs the shell out', async () => {
    const deleteDeviceSession = vi.fn(async () => answer(204));
    const { user, signOut } = renderWithShell(<DeviceSessions />, {
      issuer: {
        listDeviceSessions: vi.fn(async () => page([session('s2', 'Kelta platform', CHROME, true)])),
        deleteDeviceSession,
      },
    });
    await user.click(await screen.findByTestId('device-session-sign-out-s2'));
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('you are signed out here');
    await user.click(within(dialog).getByTestId('device-session-sign-out-confirm'));
    await waitFor(() => expect(signOut).toHaveBeenCalledOnce());
    expect(deleteDeviceSession).toHaveBeenCalledExactlyOnceWith('s2');
  });

  it('reads every page and shows a refusal', async () => {
    const listDeviceSessions = vi.fn(async (_user: string | undefined, after: string | undefined) =>
      after === undefined
        ? page([session('s1', 'Kelta', IPHONE)], 'https://id.example/acme/device-sessions?page[after]=c1')
        : page([session('s2', 'Kelta Watch', 'Kelta Watch/1.0 (watchOS 26)')]),
    );
    renderWithShell(<DeviceSessions />, { issuer: { listDeviceSessions } });
    expect(await screen.findByTestId('device-session-row-s2')).toHaveTextContent('Kelta Watch on watchOS');
    expect(listDeviceSessions).toHaveBeenNthCalledWith(2, undefined, 'c1');
  });

  it('shows the error and the empty state', async () => {
    const refused = answer(403, { errors: [{ status: '403', code: 'FORBIDDEN', detail: 'Code flow only' }] }, 'req-9');
    const first = renderWithShell(<DeviceSessions />, { issuer: { listDeviceSessions: vi.fn(async () => refused) } });
    const error = await screen.findByTestId('device-sessions-error');
    expect(error).toHaveTextContent('Code flow only');
    expect(error).toHaveTextContent('req-9');
    first.unmount();
    renderWithShell(<DeviceSessions />, { issuer: { listDeviceSessions: vi.fn(async () => page([])) } });
    expect(await screen.findByTestId('device-sessions-empty')).toBeInTheDocument();
  });

  it('reads the platform, else shows the raw string', () => {
    expect(describePlatform(IPHONE)).toEqual({ app: 'Kelta', os: 'iOS' });
    expect(describePlatform(CHROME)).toEqual({ app: 'Chrome', os: 'macOS' });
    expect(describePlatform('curl/8.0')).toBeNull();
    expect(describePlatform(null)).toBeNull();
    expect(toDeviceSession({ id: 'a', attributes: { clientId: 'kelta-native' } })?.clientName).toBe('kelta-native');
    expect(toDeviceSession({ attributes: {} })).toBeNull();
  });
});

describe('shell.device-approval (kn-dev spec p8/03 R49)', () => {
  it('approve form prefilled from ?code', async () => {
    const decideDevice = vi.fn(async () =>
      answer(201, {
        data: { type: 'device-approvals', id: 'd', attributes: { clientName: 'Kelta Watch', decision: 'approve' } },
      }),
    );
    const { user } = renderShell('/account/devices/approve?code=BCDF-GHJK', { issuer: { decideDevice } });
    const field = await screen.findByTestId('device-approval-code');
    expect(field).toHaveValue('BCDF-GHJK');
    expect(screen.getByTestId('device-approval-warning')).toHaveTextContent('Only approve a device you are holding');
    await user.click(screen.getByTestId('device-approval-approve'));
    await waitFor(() => expect(decideDevice).toHaveBeenCalledExactlyOnceWith('BCDF-GHJK', 'approve'));
    expect(await screen.findByTestId('device-approval-outcome')).toHaveTextContent(
      'Kelta Watch is signed in to your account.',
    );
  });

  it('denies, refuses a malformed code before a request, and names an unknown one', async () => {
    const decideDevice = vi.fn(async () => answer(404));
    const { user } = renderShell('/account/devices/approve', { issuer: { decideDevice } });
    const field = await screen.findByTestId('device-approval-code');
    await user.type(field, 'abc');
    await user.click(screen.getByTestId('device-approval-deny'));
    expect(await screen.findByText('Enter the 8 letters the device shows.')).toBeInTheDocument();
    expect(decideDevice).not.toHaveBeenCalled();
    await user.clear(field);
    await user.type(field, 'bcdf ghjk');
    await user.click(screen.getByTestId('device-approval-deny'));
    await waitFor(() => expect(decideDevice).toHaveBeenCalledExactlyOnceWith('BCDF-GHJK', 'deny'));
    expect(await screen.findByTestId('device-approval-error')).toHaveTextContent('unknown or has expired');
    expect(normalizeUserCode('bcdf-ghjk')).toBe('BCDFGHJK');
  });
});
