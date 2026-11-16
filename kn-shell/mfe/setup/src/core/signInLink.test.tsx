import type { JsonApiResource } from '@kn/sdk';
import { screen, waitFor } from '@testing-library/react';
import { StrictMode } from 'react';
import { describe, expect, it, vi } from 'vitest';
import { ISSUER } from '../../../../src/testing/fakes.ts';
import { answer, renderWithShell } from '../../../../src/testing/shell.tsx';
import { signInLinkAction } from './actions.ts';
import { SignInLinkDialog } from './signInLink.tsx';

const USER: JsonApiResource = {
  type: 'users',
  id: '0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a',
  attributes: { email: 'new.person@example.com' },
  links: { self: '/acme-co/api/users/0190a8f2-7b3c-7d4e-8f5a-6b7c8d9e0f1a' },
};
const LINK = `${ISSUER}/claim#token=k3y-0nce`;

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

describe('core.users.sign-in-link', () => {
  it('the link is shown once and never stored', async () => {
    const mintClaimLink = vi.fn(async () =>
      answer(201, {
        data: {
          type: 'claim-links',
          id: 'c1',
          attributes: { tenantId: 't1', userId: USER.id, url: LINK, expiresAt: '2026-11-02T12:00:00Z' },
        },
      }),
    );
    const close = vi.fn();
    const { user, storage } = renderWithShell(
      <StrictMode>
        <SignInLinkDialog collection="users" record={USER} close={close} />
      </StrictMode>,
      { issuer: { mintClaimLink } },
    );
    const dialog = await screen.findByTestId('sign-in-link-dialog');
    await user.click(screen.getByTestId('sign-in-link-create'));
    await waitFor(() => expect(dialog).toHaveTextContent(`${ISSUER}/claim#token`));
    expect(screen.getByTestId('sign-in-link-url')).toHaveTextContent(LINK);
    expect(screen.getByRole('button', { name: /copy/i })).toBeVisible();
    // One mint, even under Strict Mode.
    expect(mintClaimLink).toHaveBeenCalledTimes(1);
    expect(mintClaimLink).toHaveBeenCalledWith(USER.id);
    expect(storedEverywhere(storage)).not.toContain('k3y-0nce');

    await user.click(screen.getByTestId('sign-in-link-close'));
    expect(close).toHaveBeenCalled();
  });

  it('copies the link to the clipboard', async () => {
    const { user } = renderWithShell(<SignInLinkDialog collection="users" record={USER} close={vi.fn()} />, {
      issuer: {
        mintClaimLink: vi.fn(async () => answer(201, { data: { attributes: { url: LINK, expiresAt: null } } })),
      },
    });
    await user.click(await screen.findByTestId('sign-in-link-create'));
    await user.click(await screen.findByRole('button', { name: /copy/i }));
    // user-event's clipboard stands in for the browser's.
    expect(await navigator.clipboard.readText()).toBe(LINK);
  });

  it('a user who already has a password is told so', async () => {
    const { user } = renderWithShell(<SignInLinkDialog collection="users" record={USER} close={vi.fn()} />, {
      issuer: {
        mintClaimLink: vi.fn(async () =>
          answer(409, { errors: [{ status: '409', code: 'CREDENTIAL_EXISTS', detail: 'exists' }] }),
        ),
      },
    });
    await user.click(await screen.findByTestId('sign-in-link-create'));
    expect(await screen.findByTestId('sign-in-link-has-password')).toHaveTextContent(
      'This user already has a password.',
    );
  });

  it('another error shows its detail and request id', async () => {
    const { user } = renderWithShell(<SignInLinkDialog collection="users" record={USER} close={vi.fn()} />, {
      issuer: {
        mintClaimLink: vi.fn(async () =>
          answer(403, { errors: [{ status: '403', code: 'FORBIDDEN', detail: 'Not allowed' }] }, 'req-1'),
        ),
      },
    });
    await user.click(await screen.findByTestId('sign-in-link-create'));
    const error = await screen.findByTestId('error-message');
    expect(error).toHaveTextContent('Not allowed');
    expect(error).toHaveTextContent('req-1');
  });

  // R17: the link is minted on the admin's explicit click only, never by opening the dialog.
  it('mint_runs_only_on_click', async () => {
    const mintClaimLink = vi.fn(async () => answer(201, { data: { attributes: { url: LINK, expiresAt: null } } }));
    const { user } = renderWithShell(
      <StrictMode>
        <SignInLinkDialog collection="users" record={USER} close={vi.fn()} />
      </StrictMode>,
      { issuer: { mintClaimLink } },
    );
    await screen.findByTestId('sign-in-link-dialog');
    // R19: the dialog names the user it mints for.
    expect(screen.getByTestId('confirm-dialog-target')).toHaveTextContent('new.person@example.com');
    await new Promise((resolve) => setTimeout(resolve, 20));
    expect(mintClaimLink).not.toHaveBeenCalled();
    expect(screen.queryByTestId('sign-in-link-url')).toBeNull();
    await user.click(screen.getByTestId('sign-in-link-create'));
    await screen.findByTestId('sign-in-link-url');
    expect(mintClaimLink).toHaveBeenCalledTimes(1);
  });

  // R17: the secret leaves the block only through the clipboard: no event, no storage, no URL.
  it('secret_has_no_output_path', async () => {
    const assign = vi.spyOn(window.history, 'replaceState');
    const push = vi.spyOn(window.history, 'pushState');
    const { user, storage } = renderWithShell(<SignInLinkDialog collection="users" record={USER} close={vi.fn()} />, {
      issuer: {
        mintClaimLink: vi.fn(async () => answer(201, { data: { attributes: { url: LINK, expiresAt: null } } })),
      },
    });
    await user.click(await screen.findByTestId('sign-in-link-create'));
    await screen.findByTestId('sign-in-link-url');
    expect(storedEverywhere(storage)).not.toContain('k3y-0nce');
    expect(window.location.href).not.toContain('k3y-0nce');
    for (const call of [...assign.mock.calls, ...push.mock.calls]) {
      expect(JSON.stringify(call)).not.toContain('k3y-0nce');
    }
    // The link is text, never a link a click would follow.
    expect(screen.getByTestId('sign-in-link-url').closest('a')).toBeNull();
    assign.mockRestore();
    push.mockRestore();
  });

  it('is offered only with MANAGE_USERS', () => {
    const action = signInLinkAction;
    const context = (held: Record<string, boolean>) => ({
      collection: 'users',
      record: USER,
      permissions: { systemPermissions: held, objectPermissions: {}, fieldPermissions: {} },
    });
    expect(action?.visible?.(context({ MANAGE_USERS: true }))).toBe(true);
    expect(action?.visible?.(context({ MANAGE_USERS: false, VIEW_ALL_DATA: true }))).toBe(false);
  });
});
