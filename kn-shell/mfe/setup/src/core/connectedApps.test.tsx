// kn-dev spec p5/08 C26: the connected-app record actions. The spec's test map names
// `src/catalog/connected-apps.test.tsx`; the setup bundle's record actions keep their tests beside
// their code, as `core.users.api-tokens` does.
import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { answer, renderWithShell } from '../../../../src/testing/shell.tsx';
import { connectedAppGrantsAction, connectedAppSecretsAction } from './actions.ts';
import { ConnectedAppGrantsDialog, ConnectedAppSecretsDialog, nextCursor } from './connectedApps.tsx';

const APP: JsonApiResource = {
  type: 'connected-apps',
  id: '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a',
  attributes: { name: 'nightly-sync', clientType: 'confidential' },
  links: { self: '/acme-co/api/connected-apps/0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a' },
};
const SECRET = 'kcs_Zz9yXx8wWv7uUt6sSr5qQp4oOn3mMl2kKj1iIh0gGf9';

const secret = (id: string, extra: Record<string, unknown> = {}) => ({
  type: 'connected-app-secrets',
  id,
  attributes: {
    hint: id.slice(-4),
    createdAt: '2026-11-01T10:00:00Z',
    expiresAt: '2099-01-01T00:00:00Z',
    lastUsedAt: null,
    ...extra,
  },
});

const grant = (id: string, extra: Record<string, unknown> = {}) => ({
  type: 'connected-app-grants',
  id,
  attributes: {
    grantType: 'client_credentials',
    scope: ['api'],
    createdAt: '2026-11-01T10:00:00Z',
    lastIssuedAt: '2026-11-01T10:05:00Z',
    expiresAt: '2099-01-01T00:00:00Z',
    revokedAt: null,
    revokeReason: null,
    ...extra,
  },
  relationships: {
    connectedApp: { data: { type: 'connected-apps', id: APP.id } },
    user: { data: { type: 'users', id: 'principal-1' } },
  },
});

const refusal = (status: number, code: string, detail = 'refused') =>
  answer(status, { errors: [{ status: String(status), code, detail }] });

function storedEverywhere(storage: Storage): string {
  const values: string[] = [];
  for (const store of [storage, window.localStorage, window.sessionStorage]) {
    for (let i = 0; i < store.length; i += 1) {
      const key = store.key(i);
      values.push(`${key}=${key === null ? '' : store.getItem(key)}`);
    }
  }
  return values.join('\n');
}

const permissions = (held: boolean) => ({
  systemPermissions: { MANAGE_CONNECTED_APPS: held },
  objectPermissions: {},
  fieldPermissions: {},
});

describe('core.connected-apps.secrets', () => {
  it('needs MANAGE_CONNECTED_APPS and a confidential app', () => {
    const visible = connectedAppSecretsAction.visible;
    expect(visible?.({ permissions: permissions(true), record: APP } as never)).toBe(true);
    expect(visible?.({ permissions: permissions(false), record: APP } as never)).toBe(false);
    const publicApp = { ...APP, attributes: { ...APP.attributes, clientType: 'public' } };
    expect(visible?.({ permissions: permissions(true), record: publicApp } as never)).toBe(false);
  });

  it('a new secret is shown once and is gone after the dialog closes', async () => {
    let rows: unknown[] = [secret('s-0001')];
    const listConnectedAppSecrets = vi.fn(async () => answer(200, { data: rows }));
    const mintConnectedAppSecret = vi.fn(async () => {
      rows = [...rows, secret('s-0002')];
      return answer(201, { data: secret('s-0002', { secret: SECRET }) });
    });
    const close = vi.fn();
    const issuer = { listConnectedAppSecrets, mintConnectedAppSecret };
    const first = renderWithShell(
      <ConnectedAppSecretsDialog collection="connected-apps" record={APP} close={close} />,
      {
        issuer,
      },
    );
    const { user, storage } = first;
    expect(await screen.findByTestId('connected-app-secret-row-s-0001')).toBeVisible();
    expect(listConnectedAppSecrets).toHaveBeenCalledWith(APP.id);
    // Nothing is minted until the admin submits.
    expect(mintConnectedAppSecret).not.toHaveBeenCalled();

    await user.click(screen.getByTestId('connected-app-secret-create'));
    await user.click(screen.getByTestId('connected-app-secret-create-submit'));
    expect(await screen.findByTestId('connected-app-secret-value')).toHaveValue(SECRET);
    expect(screen.getByTestId('connected-app-secret-created')).toHaveTextContent(/will not be shown again/i);
    expect(mintConnectedAppSecret).toHaveBeenCalledTimes(1);
    expect(mintConnectedAppSecret).toHaveBeenCalledWith(APP.id, null);
    expect(await screen.findByTestId('connected-app-secret-row-s-0002')).toBeVisible();
    // The listed secrets carry only the hint.
    expect(screen.getByTestId('connected-app-secrets-table')).not.toHaveTextContent(SECRET);

    await user.click(screen.getByTestId('connected-app-secret-copy'));
    expect(await navigator.clipboard.readText()).toBe(SECRET);

    expect(storedEverywhere(storage)).not.toContain(SECRET);
    expect(window.location.href).not.toContain(SECRET);

    await user.click(screen.getByTestId('connected-app-secrets-close'));
    expect(close).toHaveBeenCalled();
    first.unmount();
    expect(document.body).not.toHaveTextContent(SECRET);

    // Opening the dialog again lists the secrets, and the value is nowhere.
    renderWithShell(<ConnectedAppSecretsDialog collection="connected-apps" record={APP} close={vi.fn()} />, {
      issuer,
    });
    expect(await screen.findByTestId('connected-app-secret-row-s-0002')).toBeVisible();
    expect(screen.queryByTestId('connected-app-secret-value')).toBeNull();
    expect(document.body.innerHTML).not.toContain(SECRET);
  });

  it('sends the chosen expiry', async () => {
    const mintConnectedAppSecret = vi.fn(async () => answer(201, { data: secret('s-0003', { secret: SECRET }) }));
    const { user } = renderWithShell(
      <ConnectedAppSecretsDialog collection="connected-apps" record={APP} close={vi.fn()} />,
      { issuer: { listConnectedAppSecrets: vi.fn(async () => answer(200, { data: [] })), mintConnectedAppSecret } },
    );
    await user.click(await screen.findByTestId('connected-app-secret-create'));
    await user.type(screen.getByTestId('connected-app-secret-expiry'), '2027-03-01');
    await user.click(screen.getByTestId('connected-app-secret-create-submit'));
    await screen.findByTestId('connected-app-secret-value');
    const sent = (mintConnectedAppSecret.mock.calls[0] as unknown[] | undefined)?.[1];
    expect(typeof sent).toBe('string');
    expect(new Date(String(sent)).getTime()).toBe(new Date('2027-03-01T23:59:59').getTime());
  });

  it('deletes a secret only after the confirm', async () => {
    let rows: unknown[] = [secret('s-0001'), secret('s-0002')];
    const deleteConnectedAppSecret = vi.fn(async (id: string) => {
      rows = rows.filter((row) => (row as { id: string }).id !== id);
      return answer(204);
    });
    const { user } = renderWithShell(
      <ConnectedAppSecretsDialog collection="connected-apps" record={APP} close={vi.fn()} />,
      {
        issuer: { listConnectedAppSecrets: vi.fn(async () => answer(200, { data: rows })), deleteConnectedAppSecret },
      },
    );
    await user.click(await screen.findByTestId('connected-app-secret-delete-s-0001'));
    expect(deleteConnectedAppSecret).not.toHaveBeenCalled();
    await user.click(screen.getByTestId('connected-app-secret-delete-confirm'));
    expect(deleteConnectedAppSecret).toHaveBeenCalledWith('s-0001');
    await waitFor(() => expect(screen.queryByTestId('connected-app-secret-row-s-0001')).toBeNull());
    expect(screen.getByTestId('connected-app-secret-row-s-0002')).toBeVisible();
  });

  it.each([
    [409, 'SECRET_LIMIT_REACHED', /two live secrets/i],
    [409, 'PUBLIC_CLIENT', /public app has no client secret/i],
    [403, 'CONSENT_EXCEEDS_CALLER', /grants you do not hold/i],
  ])('shows a %i %s as its message', async (status, code, message) => {
    const { user } = renderWithShell(
      <ConnectedAppSecretsDialog collection="connected-apps" record={APP} close={vi.fn()} />,
      {
        issuer: {
          listConnectedAppSecrets: vi.fn(async () => answer(200, { data: [] })),
          mintConnectedAppSecret: vi.fn(async () => refusal(status, code, 'server words')),
        },
      },
    );
    await user.click(await screen.findByTestId('connected-app-secret-create'));
    await user.click(screen.getByTestId('connected-app-secret-create-submit'));
    const error = await screen.findByTestId('connected-app-secrets-error');
    expect(error).toHaveTextContent(message);
    expect(screen.queryByTestId('connected-app-secret-value')).toBeNull();
  });

  it('an expiry refusal shows at the field', async () => {
    const { user } = renderWithShell(
      <ConnectedAppSecretsDialog collection="connected-apps" record={APP} close={vi.fn()} />,
      {
        issuer: {
          listConnectedAppSecrets: vi.fn(async () => answer(200, { data: [] })),
          mintConnectedAppSecret: vi.fn(async () =>
            answer(400, {
              errors: [
                {
                  status: '400',
                  code: 'VALIDATION_FAILED',
                  detail: 'expiresAt is too far away',
                  source: { pointer: '/data/attributes/expiresAt' },
                },
              ],
            }),
          ),
        },
      },
    );
    await user.click(await screen.findByTestId('connected-app-secret-create'));
    await user.type(screen.getByTestId('connected-app-secret-expiry'), '2099-03-01');
    await user.click(screen.getByTestId('connected-app-secret-create-submit'));
    expect(await screen.findByText('expiresAt is too far away')).toBeVisible();
    expect(screen.queryByTestId('connected-app-secrets-error')).toBeNull();
  });
});

describe('core.connected-apps.grants', () => {
  it('needs MANAGE_CONNECTED_APPS', () => {
    const visible = connectedAppGrantsAction.visible;
    expect(visible?.({ permissions: permissions(true), record: APP } as never)).toBe(true);
    expect(visible?.({ permissions: permissions(false), record: APP } as never)).toBe(false);
  });

  it('lists grants, filters the active ones and pages by the cursor', async () => {
    const listConnectedAppGrants = vi.fn(async (_app: string, page: { active: boolean; after?: string }) => {
      if (page.active) {
        return answer(200, { data: [grant('g-live')], links: {} });
      }
      return page.after === undefined
        ? answer(200, {
            data: [
              grant('g-live'),
              grant('g-old', { revokedAt: '2026-11-02T00:00:00Z', revokeReason: 'admin-revoke' }),
            ],
            links: { next: `https://auth.example.com/acme-co/connected-app-grants?page%5Bafter%5D=c2` },
          })
        : answer(200, { data: [grant('g-older')], links: {} });
    });
    const { user } = renderWithShell(
      <ConnectedAppGrantsDialog collection="connected-apps" record={APP} close={vi.fn()} />,
      { issuer: { listConnectedAppGrants } },
    );
    const live = await screen.findByTestId('connected-app-grant-row-g-live');
    expect(live).toHaveTextContent('client_credentials');
    expect(live).toHaveTextContent('principal-1');
    const old = screen.getByTestId('connected-app-grant-row-g-old');
    expect(old).toHaveTextContent('admin-revoke');
    // A revoked grant has nothing to revoke.
    expect(within(old).queryByRole('button')).toBeNull();
    expect(listConnectedAppGrants).toHaveBeenCalledWith(APP.id, { active: false, after: undefined });

    await user.click(screen.getByTestId('connected-app-grants-more'));
    expect(await screen.findByTestId('connected-app-grant-row-g-older')).toBeVisible();
    expect(listConnectedAppGrants).toHaveBeenCalledWith(APP.id, { active: false, after: 'c2' });
    expect(screen.queryByTestId('connected-app-grants-more')).toBeNull();

    await user.click(screen.getByTestId('connected-app-grants-active'));
    await waitFor(() => expect(screen.queryByTestId('connected-app-grant-row-g-old')).toBeNull());
    expect(screen.getByTestId('connected-app-grant-row-g-live')).toBeVisible();
    expect(listConnectedAppGrants).toHaveBeenCalledWith(APP.id, { active: true, after: undefined });
  });

  it('revokes a grant only after the confirm', async () => {
    let revoked = false;
    const listConnectedAppGrants = vi.fn(async () =>
      answer(200, {
        data: [
          revoked ? grant('g-1', { revokedAt: '2026-11-03T00:00:00Z', revokeReason: 'admin-revoke' }) : grant('g-1'),
        ],
        links: {},
      }),
    );
    const revokeConnectedAppGrant = vi.fn(async () => {
      revoked = true;
      return answer(204);
    });
    const { user } = renderWithShell(
      <ConnectedAppGrantsDialog collection="connected-apps" record={APP} close={vi.fn()} />,
      { issuer: { listConnectedAppGrants, revokeConnectedAppGrant } },
    );
    await user.click(await screen.findByTestId('connected-app-grant-revoke-g-1'));
    expect(revokeConnectedAppGrant).not.toHaveBeenCalled();
    await user.click(screen.getByTestId('connected-app-grant-revoke-confirm'));
    expect(revokeConnectedAppGrant).toHaveBeenCalledWith('g-1');
    await waitFor(() => expect(screen.getByTestId('connected-app-grant-row-g-1')).toHaveTextContent('admin-revoke'));
    expect(screen.queryByTestId('connected-app-grant-revoke-g-1')).toBeNull();
  });

  it('a refused list shows the server detail', async () => {
    renderWithShell(<ConnectedAppGrantsDialog collection="connected-apps" record={APP} close={vi.fn()} />, {
      issuer: { listConnectedAppGrants: vi.fn(async () => refusal(404, 'NOT_FOUND', 'No such app')) },
    });
    expect(await screen.findByText('No such app')).toBeVisible();
  });
});

describe('nextCursor', () => {
  it('reads page[after] from links.next', () => {
    expect(nextCursor(answer(200, { links: { next: '/acme-co/connected-app-grants?page%5Bafter%5D=abc' } }))).toBe(
      'abc',
    );
    expect(nextCursor(answer(200, { links: {} }))).toBeUndefined();
    expect(nextCursor(answer(200, {}))).toBeUndefined();
  });
});
