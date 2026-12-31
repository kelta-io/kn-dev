import type { ApiClient, ModuleRouteRequest } from '@kn/sdk';
import { ApiProvider } from '@kn/sdk/react';
import { I18nProvider, uiMessages } from '@kn/ui';
import { QueryClient, QueryClientProvider } from '@tanstack/react-query';
import { render, screen, waitFor } from '@testing-library/react';
import userEvent from '@testing-library/user-event';
import { describe, expect, it, vi } from 'vitest';
import { MediaReview } from './MediaReview.tsx';
import { MediaReview as AuthorizedMediaReview } from './MediaReviewBlock.tsx';
import { blocksMessages } from './messages.ts';
import { FakeBlocks, sampleServer } from './testing/harness.tsx';

const choices = [{ id: 'col_media', attributes: { name: 'photos', displayName: 'Photos' } }];
const policy = [{ attributes: { key: 'files.public-media-policies', value: [{ collectionId: 'col_media' }] } }];
function answer(status: number, data: unknown) {
  const body = new TextEncoder().encode(JSON.stringify(data));
  return {
    status,
    headers: new Headers({ 'content-type': 'application/vnd.api+json' }),
    body: body.buffer,
    requestId: null,
  };
}

function setup(
  route: (request: ModuleRouteRequest) => Promise<ReturnType<typeof answer>>,
  overrides: Record<string, string> = {},
) {
  const client = {
    slug: 'acme',
    get: vi.fn(async (path: string) => {
      if (path === '/api/admin/settings') return { data: { data: policy } };
      if (path === '/api/collections') return { data: { data: choices } };
      throw new Error('Catalog label unavailable');
    }),
    moduleRoute: vi.fn(route),
  } as unknown as ApiClient;
  const queries = new QueryClient({ defaultOptions: { queries: { retry: false, gcTime: 0 } } });
  render(
    <QueryClientProvider client={queries}>
      <ApiProvider client={client}>
        <I18nProvider locale="en" messages={{ ...uiMessages, ...blocksMessages, ...overrides }}>
          <MediaReview />
        </I18nProvider>
      </ApiProvider>
    </QueryClientProvider>,
  );
  return client;
}

function item(index: number) {
  return {
    id: `00000000-0000-4000-8000-${String(index).padStart(12, '0')}`,
    attributes: {
      status: 'AWAITING_APPROVAL',
      origin: 'guest',
      caption: `Visitor photo ${index}`,
      catalogRecord: ' Catalog record',
      catalogCollection: 'catalog',
      createdAt: '2026-12-30T12:00:00Z',
      expiresAt: '2027-01-10T12:00:00Z',
    },
  };
}

describe('kn.media-review', () => {
  it.each([
    { API_ACCESS: true, CUSTOMIZE_APPLICATION: true },
    { API_ACCESS: true, KN_FILES__USE: true },
    { CUSTOMIZE_APPLICATION: true, KN_FILES__USE: true },
  ])('requires every moderator permission: %j', (systemPermissions) => {
    const permissions = { systemPermissions, objectPermissions: {}, fieldPermissions: {} };
    render(
      <FakeBlocks server={sampleServer()} permissions={permissions}>
        <AuthorizedMediaReview />
      </FakeBlocks>,
    );
    expect(screen.getByTestId('fallback-forbidden')).toBeVisible();
    expect(screen.queryByTestId('kn-media-review')).toBeNull();
  });

  it('limits concurrent independent decisions to four and reports individual refusal', async () => {
    let items = Array.from({ length: 6 }, (_value, i) => item(i + 1));
    const refused = items[2]?.id;
    let concurrent = 0;
    let peak = 0;
    const decisions: string[] = [];
    setup(async (request) => {
      if (request.path.endsWith('/content')) return answer(404, {});
      if (request.method === 'GET') return answer(200, { data: items });
      const id = request.path.split('/').at(-2);
      concurrent += 1;
      peak = Math.max(peak, concurrent);
      expect(JSON.parse(String(request.body))).toEqual({
        data: { type: 'public-media-approvals', attributes: { decision: 'approve' } },
      });
      if (id) decisions.push(id);
      await new Promise((resolve) => setTimeout(resolve, 25));
      concurrent -= 1;
      if (id === refused) return answer(403, {});
      items = items.filter((row) => row.id !== id);
      return answer(200, {});
    });
    const user = userEvent.setup();
    const checked = await screen.findAllByTestId('kn-media-review-select');
    expect(checked).toHaveLength(6);
    for (const checkbox of checked) await user.click(checkbox);
    await user.click(screen.getByTestId('kn-media-review-approve-selected'));
    await waitFor(() =>
      expect(screen.getByTestId('kn-media-review-failures')).toHaveTextContent('Decision failed (status 403).'),
    );
    await waitFor(() => expect(screen.getAllByTestId('kn-media-review-item')).toHaveLength(1));
    expect(new Set(decisions).size).toBe(6);
    expect(peak).toBe(4);
    expect(screen.getByTestId('kn-media-review-failures')).toHaveTextContent(refused ?? '');
  });

  it('honors host translations while loading its own default messages', async () => {
    setup(async () => answer(200, { data: [] }), { 'blocks.mediaReview.title': 'Media moderation' });
    expect(await screen.findByRole('region', { name: 'Media moderation' })).toBeVisible();
    expect(await screen.findByText('No images to review in this collection.')).toBeVisible();
  });

  it('does not display decisions when the private list is refused', async () => {
    setup(async () => answer(403, {}));
    expect(await screen.findByText('Unable to load media for review.')).toBeVisible();
    expect(screen.queryByTestId('kn-media-review-approve')).toBeNull();
  });
});
