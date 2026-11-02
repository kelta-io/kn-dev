import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { apiError, jsonApi, list, renderWithShell } from '../../../../src/testing/shell.tsx';
import { userApiTokensAction } from './actions.ts';
import { UserApiTokensDialog } from './userApiTokens.tsx';

const USER: JsonApiResource = {
  type: 'users',
  id: '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a',
  attributes: { email: 'person@example.com' },
  links: { self: '/acme-co/api/users/0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a' },
};
const BASE = `/api/admin/users/${USER.id}/tokens`;
const TOKEN = 'klt_Zz9yXx8wWv7uUt6sSr5qQp4oOn3mMl2kKj1iIh0g';

const resource = (id: string, name: string, extra: Record<string, unknown> = {}) => ({
  type: 'personal-access-tokens',
  id,
  attributes: {
    name,
    tokenPrefix: 'klt_Zz9y',
    expiresAt: '2099-01-01T00:00:00Z',
    lastUsedAt: null,
    createdAt: '2026-11-01T10:00:00Z',
    ...extra,
  },
});

describe('core.users.api-tokens', () => {
  it('needs MANAGE_USERS', () => {
    const visible = userApiTokensAction.visible;
    const permissions = (held: boolean) => ({
      systemPermissions: { MANAGE_USERS: held },
      objectPermissions: {},
      fieldPermissions: {},
    });
    expect(visible?.({ permissions: permissions(true) } as never)).toBe(true);
    expect(visible?.({ permissions: permissions(false) } as never)).toBe(false);
  });

  it('an admin creates and revokes a user’s token', async () => {
    let rows: unknown[] = [resource('t1', 'nightly')];
    const { user, storage } = renderWithShell(
      <UserApiTokensDialog collection="users" record={USER} close={vi.fn()} />,
      {
        api: {
          [`GET ${BASE}`]: () => list(rows),
          [`POST ${BASE}`]: () => {
            rows = [...rows, resource('t2', 'deploy')];
            return jsonApi(201, { data: resource('t2', 'deploy', { token: TOKEN }) });
          },
          [`DELETE ${BASE}/t1`]: () => {
            rows = rows.filter((row) => (row as { id: string }).id !== 't1');
            return jsonApi(204);
          },
        },
      },
    );
    expect(await screen.findByTestId('user-api-token-row-t1')).toHaveTextContent('nightly');

    await user.click(screen.getByTestId('create-user-api-token-button'));
    await user.type(screen.getByTestId('user-api-token-name'), 'deploy');
    await user.click(screen.getByTestId('create-user-api-token-submit'));
    expect(await screen.findByTestId('user-api-token-value')).toHaveValue(TOKEN);
    expect(await screen.findByTestId('user-api-token-row-t2')).toBeInTheDocument();
    await user.click(screen.getByTestId('copy-user-api-token-button'));
    expect(await navigator.clipboard.readText()).toBe(TOKEN);
    expect(storage.length === 0 || !JSON.stringify(storage).includes(TOKEN)).toBe(true);

    await user.click(screen.getByTestId('revoke-user-api-token-t1'));
    await user.click(screen.getByTestId('revoke-user-api-token-confirm'));
    await waitFor(() => expect(screen.queryByTestId('user-api-token-row-t1')).toBeNull());
  });

  it('a grant holder’s tokens: only a platform admin', async () => {
    const { user } = renderWithShell(<UserApiTokensDialog collection="users" record={USER} close={vi.fn()} />, {
      api: {
        [`GET ${BASE}`]: () => list([]),
        [`POST ${BASE}`]: () => apiError(403, 'FORBIDDEN', 'Platform admins are managed by platform admins'),
      },
    });
    await screen.findByTestId('user-api-tokens-empty');
    await user.click(screen.getByTestId('create-user-api-token-button'));
    await user.type(screen.getByTestId('user-api-token-name'), 'x');
    await user.click(screen.getByTestId('create-user-api-token-submit'));
    expect(await screen.findByTestId('error-message')).toHaveTextContent(
      'Only a platform admin can manage this user’s tokens.'.replace('’', "'"),
    );
  });

  it('closes on Done', async () => {
    const close = vi.fn();
    const { user } = renderWithShell(<UserApiTokensDialog collection="users" record={USER} close={close} />, {
      api: { [`GET ${BASE}`]: () => list([]) },
    });
    await user.click(await screen.findByTestId('user-api-tokens-close'));
    expect(close).toHaveBeenCalled();
  });
});
