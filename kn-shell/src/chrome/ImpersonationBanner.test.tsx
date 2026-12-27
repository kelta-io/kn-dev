import { screen } from '@testing-library/react';
import { afterEach, describe, expect, it, vi } from 'vitest';
import { holdImpersonation } from '../auth/impersonation.ts';
import { list, renderShell, renderWithShell } from '../testing/shell.tsx';
import { Banners } from './Banners.tsx';
import { ImpersonationBanner } from './ImpersonationBanner.tsx';

const NOW = new Date('2026-12-16T10:00:00Z');

describe('the impersonation banner (kn-dev spec p10/14 R50)', () => {
  afterEach(() => holdImpersonation(null));

  it('shows the target and the end action', async () => {
    holdImpersonation({
      id: 'imp-1',
      token: 'tok',
      expiresAt: new Date(NOW.getTime() + 14 * 60_000 + 1000),
      targetName: 'Ada Lovelace',
    });
    const onEnd = vi.fn();
    const { user } = renderWithShell(<ImpersonationBanner onEnd={onEnd} now={() => NOW} />, {
      impersonation: { by: 'Sam Support', mode: 'read-only' },
    });
    const banner = screen.getByTestId('impersonation-banner');
    expect(banner).toHaveAttribute('role', 'status');
    expect(banner).toHaveTextContent('Acting as Ada Lovelace, for 15 min, by Sam Support.');
    expect(banner).toHaveTextContent('Read only.');
    await user.click(screen.getByTestId('impersonation-end'));
    expect(onEnd).toHaveBeenCalledTimes(1);
  });

  it('shows nothing for an ordinary caller', () => {
    renderWithShell(<ImpersonationBanner />);
    expect(screen.queryByTestId('impersonation-banner')).not.toBeInTheDocument();
  });

  it('sits above the frame', async () => {
    renderShell('/app/home', {
      api: { 'GET /api/collections': () => list([]) },
      impersonation: { by: 'Sam Support', mode: 'read-only' },
      // `Workspace` mounts the banners beside the router, before it.
      wrap: (router) => (
        <>
          <Banners />
          {router}
        </>
      ),
    });
    const frame = await screen.findByTestId('app-frame');
    const banner = screen.getByTestId('impersonation-banner');
    expect(frame).not.toContainElement(banner);
    expect(banner.compareDocumentPosition(frame) & Node.DOCUMENT_POSITION_FOLLOWING).not.toBe(0);
  });

  it('the token is never written to storage', () => {
    holdImpersonation({ id: 'imp-1', token: 'secret-token', expiresAt: NOW, targetName: 'Ada' });
    for (const store of [window.localStorage, window.sessionStorage]) {
      for (let index = 0; index < store.length; index += 1) {
        const key = store.key(index) ?? '';
        expect(key).not.toContain('secret-token');
        expect(store.getItem(key) ?? '').not.toContain('secret-token');
      }
    }
    expect(document.cookie).not.toContain('secret-token');
  });
});
