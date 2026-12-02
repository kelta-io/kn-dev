import { screen, waitFor, within } from '@testing-library/react';
import { describe, expect, it, vi } from 'vitest';
import { answer, renderWithShell } from '../testing/shell.tsx';
import { AppConsents, nextCursor } from './AppConsents.tsx';

const consent = (id: string, appName: string, scopes: string[]) => ({
  type: 'app-consents',
  id,
  attributes: {
    clientId: 'kca_0123456789abcdefghjkmnpqrs',
    appName,
    scopes,
    grantedAt: '2026-11-01T10:00:00Z',
    updatedAt: '2026-11-02T10:00:00Z',
  },
  relationships: { connectedApp: { data: { type: 'connected-apps', id: `app-${id}` } } },
});

const page = (rows: unknown[], next: string | null = null) =>
  answer(200, { data: rows, links: { self: 'x', first: 'x', next } });

describe('shell.app-consents', () => {
  it('lists consents with scope text', async () => {
    const listAppConsents = vi.fn(async (after: string | undefined) =>
      after === undefined
        ? page(
            [consent('c1', 'Acme Reports', ['openid', 'api'])],
            'https://id.example/acme/app-consents?page[after]=1.c1',
          )
        : page([consent('c2', 'Second', ['email'])]),
    );
    renderWithShell(<AppConsents />, { issuer: { listAppConsents } });
    const row = await screen.findByTestId('app-consent-row-c1');
    expect(row).toHaveTextContent('Acme Reports');
    expect(row).toHaveTextContent('Confirm who you are');
    expect(row).toHaveTextContent('Read and change your data');
    expect(row).not.toHaveTextContent('api');
    expect(await screen.findByTestId('app-consent-row-c2')).toHaveTextContent('Your email address');
    expect(listAppConsents).toHaveBeenNthCalledWith(2, '1.c1');
  });

  // kn-dev spec p8/07 C12: a URL client's publisher is the host of its client_id, never its name.
  it("shows a URL client's publisher", async () => {
    const urlClient = {
      type: 'app-consents',
      id: 'c3',
      attributes: {
        clientId: 'https://agent.example.test/oauth/client.json',
        appName: 'Example Agent',
        clientName: 'Example Agent',
        scopes: [],
        resources: ['https://app.example.test/acme/modules/kn-mcp'],
        grantedAt: '2026-11-01T10:00:00Z',
        updatedAt: '2026-11-02T10:00:00Z',
      },
      relationships: { connectedApp: { data: null } },
    };
    renderWithShell(<AppConsents />, {
      issuer: {
        listAppConsents: vi.fn(async () => page([urlClient, consent('c1', 'Acme Reports', ['openid'])])),
      },
    });
    expect(await screen.findByTestId('app-consent-publisher-c3')).toHaveTextContent('Published by agent.example.test');
    expect(screen.getByTestId('app-consent-row-c3')).toHaveTextContent(
      'Act for you at https://app.example.test/acme/modules/kn-mcp',
    );
    expect(screen.queryByTestId('app-consent-publisher-c1')).toBeNull();
  });

  it('withdraws only after the confirm', async () => {
    let rows = [consent('c1', 'Acme Reports', ['openid'])];
    const withdrawAppConsent = vi.fn(async () => {
      rows = [];
      return answer(204);
    });
    const { user } = renderWithShell(<AppConsents />, {
      issuer: { listAppConsents: vi.fn(async () => page(rows)), withdrawAppConsent },
    });
    await user.click(await screen.findByTestId('withdraw-app-consent-c1'));
    const dialog = await screen.findByRole('alertdialog');
    expect(dialog).toHaveTextContent('Acme Reports is signed out at once');
    expect(withdrawAppConsent).not.toHaveBeenCalled();
    await user.click(within(dialog).getByTestId('withdraw-app-consent-confirm'));
    await waitFor(() => expect(withdrawAppConsent).toHaveBeenCalledExactlyOnceWith('c1'));
    expect(await screen.findByTestId('app-consents-empty')).toBeInTheDocument();
  });

  it('shows the empty state', async () => {
    renderWithShell(<AppConsents />, { issuer: { listAppConsents: vi.fn(async () => page([])) } });
    expect(await screen.findByTestId('app-consents-empty')).toHaveTextContent('No app has access to your account.');
  });

  it("shows a refusal's detail", async () => {
    const refused = answer(
      403,
      { errors: [{ status: '403', code: 'FORBIDDEN', detail: 'A signed-in session is required' }] },
      'req-1',
    );
    renderWithShell(<AppConsents />, { issuer: { listAppConsents: vi.fn(async () => refused) } });
    const error = await screen.findByTestId('app-consents-error');
    expect(error).toHaveTextContent('A signed-in session is required');
    expect(error).toHaveTextContent('req-1');
  });

  it('reads the cursor from links.next only', () => {
    expect(nextCursor({ links: { next: 'https://id.example/a/app-consents?page[after]=5.x&page[size]=25' } })).toBe(
      '5.x',
    );
    expect(nextCursor({ links: { next: null } })).toBeUndefined();
    expect(nextCursor(undefined)).toBeUndefined();
  });
});
