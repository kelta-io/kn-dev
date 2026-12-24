// "My profile" (kn-dev spec p8/27 R20, R21, R25).
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { apiError, jsonApi, list, renderShell } from '../testing/shell.tsx';
import { localeChoices, readProfile } from './ProfileDialog.tsx';

const me = (editable: string[]) => () =>
  jsonApi(200, {
    data: {
      type: 'principals',
      id: 'u1',
      attributes: {
        email: 'ada@example.com',
        firstName: 'Ada',
        lastName: 'Lovelace',
        ownLocale: null,
        timezone: 'Europe/London',
      },
    },
    meta: { editable },
  });

const menus = [
  {
    id: 'user',
    name: 'user',
    displayName: 'User',
    region: 'user',
    sortOrder: 0,
    items: [
      { key: 'profile', action: 'shell.profile', label: 'My profile' },
      { key: 'sign-out', action: 'shell.sign-out' },
    ],
  },
] as never;

async function open(handlers: Record<string, () => Response | Promise<Response>>) {
  const view = renderShell('/app/home', {
    menus,
    settings: { 'ui.locales': ['en_US', 'fr_FR'] },
    api: { 'GET /api/collections': () => list([]), ...handlers },
  });
  await view.user.click(await screen.findByTestId('user-menu-button'));
  await view.user.click(await screen.findByTestId('user-menu-profile'));
  await screen.findByTestId('profile-dialog');
  return view;
}

describe('my profile', () => {
  it('sends one PATCH with the changed fields, null for the workspace default, then re-reads', async () => {
    const view = await open({
      'GET /api/me': me(['firstName', 'lastName', 'locale', 'timezone']),
      'PATCH /api/me': () => jsonApi(200, { data: { type: 'principals', id: 'u1', attributes: {} } }),
    });
    const first = await screen.findByTestId('profile-first-name');
    expect(first).toHaveValue('Ada');
    await view.user.clear(first);
    await view.user.type(first, 'Augusta');
    await view.user.selectOptions(screen.getByTestId('profile-locale'), 'fr_FR');
    await view.user.selectOptions(screen.getByTestId('profile-timezone'), '');
    await view.user.click(screen.getByTestId('profile-save'));
    await waitFor(() => expect(view.requests.filter((request) => request.method === 'PATCH')).toHaveLength(1));
    const patch = view.requests.find((request) => request.method === 'PATCH');
    expect(patch?.path).toBe('/api/me');
    expect(patch?.body).toEqual({
      data: { type: 'principals', id: 'u1', attributes: { firstName: 'Augusta', locale: 'fr_FR', timezone: null } },
    });
    await waitFor(() => expect(view.shell.refreshMe).toHaveBeenCalledTimes(1));
    await waitFor(() => expect(screen.queryByTestId('profile-dialog')).toBeNull());
  });

  it('shows a field the server does not allow read-only, and the email always', async () => {
    await open({ 'GET /api/me': me(['locale', 'timezone']) });
    expect(await screen.findByTestId('profile-first-name')).toBeDisabled();
    expect(screen.getByTestId('profile-last-name')).toBeDisabled();
    expect(screen.getByTestId('profile-email')).toHaveAttribute('readonly');
    expect(screen.getByTestId('profile-locale')).toBeEnabled();
  });

  it('says so when the write is refused', async () => {
    const view = await open({
      'GET /api/me': me(['firstName']),
      'PATCH /api/me': () => apiError(403, 'FORBIDDEN'),
    });
    const first = await screen.findByTestId('profile-first-name');
    await view.user.type(first, 'x');
    await view.user.click(screen.getByTestId('profile-save'));
    expect(await screen.findByTestId('profile-problem')).toHaveTextContent('You cannot change that.');
    expect(view.shell.refreshMe).not.toHaveBeenCalled();
  });
});

describe('profile helpers', () => {
  it('reads the raw own values and the editable list', () => {
    const profile = readProfile({
      data: { id: 'u1', attributes: { email: 'a@b.c', firstName: 'A', ownLocale: 'en_GB' } },
      meta: { editable: ['firstName'] },
    });
    expect(profile.values).toEqual({ firstName: 'A', lastName: '', locale: 'en_GB', timezone: '' });
    expect(profile.id).toBe('u1');
    expect([...profile.editable]).toEqual(['firstName']);
  });

  it('adds the own locale to the choices when the setting lacks it', () => {
    expect(localeChoices(['en_US'], 'xx_XX')).toEqual(['en_US', 'xx_XX']);
    expect(localeChoices(undefined, '')).toEqual([]);
  });
});
