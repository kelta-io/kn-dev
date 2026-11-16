import { createApiClient } from '@kn/sdk';
import { I18nProvider } from '@kn/ui';
import { render, screen, waitFor, within } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { writeSession } from '../auth/storage.ts';
import { MESSAGES } from '../i18n/messages.ts';
import { ISSUER_BASE, MemoryStorage, ORIGIN, recordingNavigation } from '../testing/fakes.ts';
import { apiError, jsonApi } from '../testing/shell.tsx';
import { RECENT_TENANTS_KEY } from '../workspaces/recent.ts';
import { Chooser } from './Chooser.tsx';

const NOW = Date.parse('2026-11-01T12:00:00Z');

function remember(storage: Storage, ...slugs: string[]): void {
  storage.setItem(
    RECENT_TENANTS_KEY,
    JSON.stringify(
      slugs.map((slug, i) => ({
        slug,
        name: `Workspace ${slug}`,
        users: [{ email: `user@example.com`, name: 'User' }],
        lastUsedAt: NOW - i,
      })),
    ),
  );
}

function renderChooser(tenants: (slug: string) => Response, storage = new MemoryStorage()) {
  const navigation = recordingNavigation();
  const requested: Array<{ slug: string; authorization: string | null }> = [];
  const apiFor = (slug: string) =>
    createApiClient({
      slug,
      origin: ORIGIN,
      timeoutMs: () => 5_000,
      sleep: () => Promise.resolve(),
      fetch: vi.fn(async (_input: RequestInfo | URL, init: RequestInit = {}) => {
        requested.push({ slug, authorization: new Headers(init.headers).get('Authorization') });
        return tenants(slug);
      }) as unknown as typeof fetch,
    });
  const user = userEvent.setup();
  render(
    <I18nProvider messages={MESSAGES}>
      <Chooser deps={{ apiFor, navigation, localStorage: storage, now: () => NOW }} />
    </I18nProvider>,
  );
  return { navigation, requested, storage, user };
}

const found = (slug: string) =>
  jsonApi(200, { data: [{ type: 'tenants', id: slug, attributes: { name: `Workspace ${slug}` } }] });
const missing = () => apiError(404, 'TENANT_NOT_FOUND');

describe('workspace chooser', () => {
  it('lists remembered workspaces with a Signed in mark for a live session, and makes no call', async () => {
    const storage = new MemoryStorage();
    remember(storage, 'acme-co', 'other-co');
    writeSession(storage, 'acme-co', {
      accessToken: 'a',
      idToken: 'i',
      expiresAt: NOW + 60_000,
      issuer: `${ISSUER_BASE}/acme-co`,
    });
    const { requested } = renderChooser(found, storage);
    const live = screen.getByTestId('recent-tenant-acme-co');
    expect(live).toHaveTextContent('Workspace acme-co');
    expect(screen.getByLabelText('Signed in')).toBeVisible();
    expect(live).toContainElement(screen.getByLabelText('Signed in'));
    expect(screen.getByTestId('recent-tenant-other-co')).toBeVisible();
    expect(screen.getByRole('textbox', { name: /workspace/i })).toBeVisible();
    expect(requested).toEqual([]);
  });

  it('a found workspace loads its app', async () => {
    const storage = new MemoryStorage();
    remember(storage, 'acme-co');
    const { navigation, user, requested } = renderChooser(found, storage);
    await user.click(screen.getByTestId('recent-tenant-acme-co'));
    await waitFor(() => expect(navigation.moves).toEqual([['assign', '/acme-co/app']]));
    // The check is anonymous.
    expect(requested).toEqual([{ slug: 'acme-co', authorization: null }]);
  });

  it('a mistyped workspace shows not found and stays', async () => {
    const { navigation, user } = renderChooser(missing);
    await user.type(screen.getByRole('textbox', { name: /workspace/i }), 'no-such-co');
    await user.click(screen.getByRole('button', { name: /go to workspace/i }));
    expect(await screen.findByTestId('workspace-not-found')).toHaveTextContent('no-such-co');
    expect(navigation.moves).toEqual([]);
  });

  it('not found on a remembered workspace offers Forget', async () => {
    const storage = new MemoryStorage();
    remember(storage, 'gone-co', 'acme-co');
    const { user } = renderChooser(missing, storage);
    await user.click(screen.getByTestId('recent-tenant-gone-co'));
    const notFound = await screen.findByTestId('workspace-not-found');
    await user.click(within(notFound).getByRole('button', { name: 'Forget' }));
    expect(screen.queryByTestId('recent-tenant-gone-co')).toBeNull();
    expect(screen.getByTestId('recent-tenant-acme-co')).toBeVisible();
    expect(storage.getItem(RECENT_TENANTS_KEY)).not.toContain('gone-co');
  });

  it('a slug that breaks the pattern is refused without a call', async () => {
    const { user, requested } = renderChooser(found);
    await user.type(screen.getByRole('textbox', { name: /workspace/i }), 'Bad Slug!');
    await user.click(screen.getByRole('button', { name: /go to workspace/i }));
    expect(await screen.findByRole('alert')).toHaveTextContent('lower-case');
    expect(requested).toEqual([]);
  });

  it('a busy service says try again and stays', async () => {
    const { user, navigation } = renderChooser(() => apiError(503, 'SERVICE_UNAVAILABLE'));
    await user.type(screen.getByRole('textbox', { name: /workspace/i }), 'acme-co');
    await user.click(screen.getByRole('button', { name: /go to workspace/i }));
    expect(await screen.findByRole('alert')).toHaveTextContent('Try again');
    expect(navigation.moves).toEqual([]);
  });
});
