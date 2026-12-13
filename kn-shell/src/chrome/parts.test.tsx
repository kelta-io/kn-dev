import { fireEvent, screen } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, renderShell, renderWithShell } from '../testing/shell.tsx';
import { THEME } from '../testing/theme.ts';
import { Brand } from './parts.tsx';

const LOGO = { light: 'https://images.example.com/light.png', dark: 'https://images.example.com/dark.png' };

describe('chrome/parts › Brand (spec p2/23 R11)', () => {
  it('without a theme logo, the product mark', () => {
    renderWithShell(<Brand />, { theme: THEME });
    expect(screen.getByTestId('brand-mark')).toHaveAttribute('alt', 'Kelta');
    expect(screen.queryByTestId('brand-logo')).toBeNull();
    expect(screen.getByText('Acme Co')).toBeVisible();
  });

  it('the logo of the resolved mode, named by the workspace', () => {
    renderWithShell(<Brand />, { theme: { ...THEME, logo: LOGO, defaultMode: 'dark' } });
    const logo = screen.getByTestId('brand-logo');
    expect(logo).toHaveAttribute('src', LOGO.dark);
    expect(logo).toHaveAttribute('alt', 'Acme Co');
    expect(screen.queryByTestId('brand-mark')).toBeNull();
  });

  it('a logo that fails to load falls back to the mark', () => {
    renderWithShell(<Brand />, { theme: { ...THEME, logo: LOGO, defaultMode: 'light' } });
    const logo = screen.getByTestId('brand-logo');
    expect(logo).toHaveAttribute('src', LOGO.light);
    fireEvent.error(logo);
    expect(screen.queryByTestId('brand-logo')).toBeNull();
    expect(screen.getByTestId('brand-mark')).toBeVisible();
  });
});

describe('chrome/parts › the brand name (kn-dev spec p9/08 R13)', () => {
  it('Brand uses ui.brand.name', () => {
    const named = renderWithShell(<Brand />, {
      theme: { ...THEME, logo: LOGO, defaultMode: 'light' },
      settings: { 'ui.brand.name': 'East Clinic' },
    });
    expect(screen.getByTestId('brand-logo')).toHaveAttribute('alt', 'East Clinic');
    expect(screen.getByText('East Clinic')).toBeVisible();
    expect(screen.queryByText('Acme Co')).toBeNull();
    named.unmount();

    // Without a logo, the name shown beside the mark.
    const mark = renderWithShell(<Brand />, { theme: THEME, settings: { 'ui.brand.name': 'East Clinic' } });
    expect(screen.getByText('East Clinic')).toBeVisible();
    mark.unmount();

    // `null` (unset) is the workspace name, as before.
    renderWithShell(<Brand />, { theme: { ...THEME, logo: LOGO }, settings: { 'ui.brand.name': null } });
    expect(screen.getByTestId('brand-logo')).toHaveAttribute('alt', 'Acme Co');
    expect(screen.getByText('Acme Co')).toBeVisible();
  });
});

describe('chrome/parts › the app frame (kn-dev spec ops/ui-ledger R21)', () => {
  it('the app bar draws the default frame', async () => {
    renderShell('/app/home', {
      api: { 'GET /api/collections': () => list([]) },
    });
    const bar = (await screen.findByTestId('user-menu-button')).closest('header');
    // 56 px (min-h-14 at the 4 px unit), the brand first, the nav landmark, then the user menu.
    expect(bar).toHaveClass('kn-app-bar', 'min-h-14', 'bg-surface');
    expect(bar?.querySelector('nav#main-navigation')).not.toBeNull();
    expect(bar?.closest('[data-ui-style]')).toBeNull();
  });
});
