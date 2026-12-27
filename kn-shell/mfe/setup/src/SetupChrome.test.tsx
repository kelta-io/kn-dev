import { screen, within } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { list, SEED_ROUTES } from '../../../src/testing/shell.tsx';
import { renderSetup } from './testing.tsx';

describe('setup navigation', () => {
  it('uses permitted metadata entries and marks the current page', async () => {
    const { user } = renderSetup('/setup', {
      system: { VIEW_SETUP: true },
      api: { 'GET /api/collections': () => list([], '/api/collections', 0) },
    });
    // `core.setup` is a view now (spec p2/41): the chrome renders around it whatever the view does.
    const navigation = await screen.findByRole('navigation', { name: 'Setup' });
    expect(within(navigation).getByRole('link', { name: 'Setup' })).toHaveAttribute('aria-current', 'page');
    // On the setup home every group is closed (kn-dev spec p8/36 R12).
    for (const group of within(navigation).getAllByRole('button')) {
      expect(group).toHaveAttribute('aria-expanded', 'false');
      await user.click(group);
    }
    const expected = SEED_ROUTES.filter((row) => row.setupCategory !== null && row.permissions.includes('VIEW_SETUP'));
    for (const row of expected) {
      expect(within(navigation).getByRole('link', { name: row.title ?? row.name })).toBeInTheDocument();
    }
    expect(within(navigation).queryByRole('link', { name: 'Users' })).toBeNull();
    expect(within(navigation).queryByText('Administration')).toBeNull();
  });

  it('renders setup rows of the shell slots, never app rows', async () => {
    const action = (label: string) => ({
      kind: 'component',
      ref: 'kn.action-button',
      params: { label, route: 'core.setup' },
    });
    const row = { collection: null, title: null, sortOrder: 0 };
    renderSetup('/setup', {
      system: { VIEW_SETUP: true },
      api: { 'GET /api/collections': () => list([], '/api/collections', 0) },
      slotAssignments: [
        { ...row, name: 'tenant.setup', slot: 'shell.header', area: 'setup', target: action('Setup item') },
        { ...row, name: 'tenant.over', slot: 'shell.overlay', area: 'setup', target: action('Setup overlay') },
        { ...row, name: 'tenant.app', slot: 'shell.header', area: 'app', target: action('App item') },
      ],
    });
    expect(await screen.findByRole('link', { name: 'Setup item' })).toBeInTheDocument();
    expect(screen.getByRole('link', { name: 'Setup overlay' })).toBeInTheDocument();
    expect(screen.queryByRole('link', { name: 'App item' })).not.toBeInTheDocument();
  });
});
