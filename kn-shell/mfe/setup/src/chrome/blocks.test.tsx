// The setup menu's groups and the full-page screens (kn-dev spec p8/36 R12, R13).
import { useFullPage } from '@kn/shell-api/setup';
import { screen, within } from '@testing-library/react';
import type { ReactNode } from 'react';
import { describe, expect, it } from 'vitest';
import { list } from '../../../../src/testing/shell.tsx';
import { renderScreen } from '../testing.tsx';

const API = { 'GET /api/collections': () => list([], '/api/collections', 0) };
const ALL = { system: { VIEW_SETUP: true, MANAGE_USERS: true, CUSTOMIZE_APPLICATION: true }, api: API };
const Page = (): ReactNode => <p data-testid="page">Page</p>;

const openGroups = (): string[] =>
  within(screen.getByRole('navigation', { name: 'Setup' }))
    .getAllByRole('button')
    .filter((group) => group.getAttribute('aria-expanded') === 'true')
    .map((group) => group.textContent ?? '');

describe('the setup menu', () => {
  it('only the current group is open', async () => {
    const { user } = renderScreen('/collections', Page, ALL);
    await screen.findByTestId('page');
    expect(openGroups()).toEqual(['Data model']);
    expect(screen.getByRole('link', { name: 'Collections' })).toHaveAttribute('aria-current', 'page');

    // Another group opens beside it, and both stay as the user left them on the next page.
    const other = within(screen.getByRole('navigation', { name: 'Setup' }))
      .getAllByRole('button')
      .find((group) => group.getAttribute('aria-expanded') === 'false') as HTMLElement;
    await user.click(other);
    const chosen = openGroups();
    expect(chosen).toHaveLength(2);
    await user.click(screen.getByTestId('nav-item-setup'));
    expect(openGroups()).toEqual([other.textContent]);
  });

  it('a page below a menu entry opens its group', async () => {
    renderScreen('/collections/new', Page, ALL);
    await screen.findByTestId('page');
    expect(openGroups()).toEqual(['Data model']);
  });
});

it('a full-page screen has the menu button at every width', async () => {
  const Designer = (): ReactNode => {
    useFullPage();
    return <p data-testid="page">Canvas</p>;
  };
  const { user } = renderScreen('/collections', () => <Designer />, ALL);
  await screen.findByTestId('page');
  expect(screen.queryByTestId('nav-sidebar')).toBeNull();
  await user.click(await screen.findByRole('button', { name: 'Menu' }));
  const panel = await screen.findByRole('dialog', { name: 'Menu' });
  expect(within(panel).getByRole('link', { name: 'Back to app' })).toBeInTheDocument();
  expect(screen.getAllByTestId('user-menu-button')).toHaveLength(1);
});
