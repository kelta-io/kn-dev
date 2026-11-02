import { screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, SEED_ROUTES } from '../../../src/testing/shell.tsx';
import { renderSetup } from './testing.tsx';

describe('setup navigation', () => {
  it('uses permitted metadata entries and marks the current page', async () => {
    renderSetup('/setup', {
      system: { VIEW_SETUP: true },
      api: { 'GET /api/collections': () => list([], '/api/collections', 0) },
    });
    await screen.findByTestId('setup-home-page');
    const navigation = screen.getByRole('navigation', { name: 'Setup' });
    expect(within(navigation).getByRole('link', { name: 'Setup' })).toHaveAttribute('aria-current', 'page');
    const expected = SEED_ROUTES.filter((row) => row.setupCategory !== null && row.permissions.includes('VIEW_SETUP'));
    for (const row of expected) {
      expect(within(navigation).getByRole('link', { name: row.title ?? row.name })).toBeInTheDocument();
    }
    expect(within(navigation).queryByRole('link', { name: 'Users' })).toBeNull();
    expect(within(navigation).queryByText('Administration')).toBeNull();
  });
});
