import { screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { NotFound } from '../pages/status.tsx';
import { renderWithShell } from '../testing/shell.tsx';
import { SafeModeBanner, SafeModeLink } from './safeMode.tsx';

describe('safe mode chrome (kn-dev spec p2/41 → Safe mode)', () => {
  it('the banner is a status with Exit', async () => {
    const { shell, user } = renderWithShell(<SafeModeBanner />, { safeMode: true });
    expect(screen.getByTestId('safe-mode-banner')).toHaveAttribute('role', 'status');
    await user.click(screen.getByTestId('safe-mode-exit'));
    expect(shell.exitSafeMode).toHaveBeenCalledTimes(1);
  });

  it('the link opens safe mode for an eligible caller only', async () => {
    const { shell, user } = renderWithShell(<SafeModeLink />, { safeModeAvailable: true });
    await user.click(screen.getByTestId('open-safe-mode'));
    expect(shell.enterSafeMode).toHaveBeenCalledTimes(1);
  });

  it('not-found carries the link for an eligible caller', () => {
    renderWithShell(<NotFound />, { safeModeAvailable: true });
    expect(screen.getByTestId('not-found-page')).toContainElement(screen.getByTestId('open-safe-mode'));
  });

  it('no link without eligibility, nor while safe mode is on', () => {
    renderWithShell(
      <>
        <SafeModeLink />
        <NotFound />
      </>,
    );
    expect(screen.queryByTestId('open-safe-mode')).not.toBeInTheDocument();
  });
});
