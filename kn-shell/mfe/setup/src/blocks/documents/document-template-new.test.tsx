// `kn.document-template-new` (kn-dev spec p6/17 R36, the document half).
import { screen, waitFor } from '@testing-library/react';
import { describe, expect, it } from 'vitest';
import { type ApiHandler, apiError, jsonApi, list, SEED_ROUTES } from '../../../../../src/testing/shell.tsx';
import { renderBlock } from '../../testing.tsx';
import { deriveKey } from './model.ts';
import { NewTemplate } from './NewTemplate.tsx';

const PROPS = { editRoute: 'core.document-templates.edit', listRoute: 'core.document-templates' };
const ID = '0190a000-0000-7000-8000-00000000d001';

const [seed] = SEED_ROUTES;
if (seed === undefined) throw new Error('no seeded route');
const ROWS = [
  ...SEED_ROUTES,
  { ...seed, id: 'dt-list', name: 'core.document-templates', path: '/document-templates' },
  { ...seed, id: 'dt-edit', name: 'core.document-templates.edit', path: '/document-templates/:id' },
];

function render(overrides: Record<string, ApiHandler> = {}) {
  return renderBlock(NewTemplate, PROPS, {
    rows: ROWS,
    api: {
      'GET /api/collections': () =>
        list(
          [{ type: 'collections', id: 'c1', attributes: { name: 'orders', displayName: 'Orders', active: true } }],
          '/api/collections',
        ),
      'POST /api/document-templates': (request) =>
        jsonApi(201, { data: { ...(request.body as { data: object }).data, id: ID } }),
      ...overrides,
    },
  });
}

type User = ReturnType<typeof renderBlock>['user'];
const fill = async (user: User, name = 'Order letter') => {
  await screen.findByRole('option', { name: 'Orders' });
  await user.type(screen.getByLabelText(/^Name/), name);
  await user.selectOptions(screen.getByLabelText(/^Collection/), 'orders');
};
const create = () => screen.getByRole('button', { name: 'Create' });

describe('kn.document-template-new', () => {
  it('creates an inactive template holding its name and opens the editor', async () => {
    const { router, requests, user } = render();
    expect(create()).toBeDisabled();
    await fill(user);
    expect(screen.getByLabelText(/^Key/)).toHaveValue('order-letter');
    await user.click(create());
    await waitFor(() => expect(router.state.location.pathname).toBe(`/document-templates/${ID}`));
    expect(requests.find((request) => request.method === 'POST')?.body).toEqual({
      data: {
        type: 'document-templates',
        attributes: {
          key: 'order-letter',
          label: 'Order letter',
          collection: 'orders',
          active: false,
          body: [{ type: 'paragraph', content: [{ type: 'text', text: 'Order letter' }] }],
        },
      },
    });
  });

  it('keeps a typed key when the name changes', async () => {
    const { user } = render();
    await fill(user);
    const key = screen.getByLabelText(/^Key/);
    await user.clear(key);
    expect(create()).toBeDisabled();
    await user.type(key, 'letter');
    await user.type(screen.getByLabelText(/^Name/), ' two');
    expect(key).toHaveValue('letter');
  });

  it('shows a refusal at its field and keeps the form', async () => {
    const { router, user } = render({
      'POST /api/document-templates': () =>
        jsonApi(400, {
          errors: [
            {
              status: '400',
              code: 'unique',
              detail: 'Value must be unique',
              source: { pointer: '/data/attributes/key' },
            },
          ],
        }),
    });
    await fill(user);
    const before = router.state.location.pathname;
    await user.click(create());
    expect(await screen.findByText('Value must be unique')).toBeVisible();
    expect(screen.getByLabelText(/^Key/)).toBeInvalid();
    expect(screen.queryByTestId('error-message')).toBeNull();
    expect(router.state.location.pathname).toBe(before);
    await user.type(screen.getByLabelText(/^Key/), '-2');
    expect(screen.queryByText('Value must be unique')).toBeNull();
    expect(create()).toBeEnabled();
  });

  it('says a refusal that names no field above the buttons', async () => {
    const { user } = render({
      'POST /api/document-templates': () => apiError(403, 'FORBIDDEN', 'You may not customize this workspace'),
    });
    await fill(user);
    await user.click(create());
    expect(await screen.findByTestId('error-message')).toHaveTextContent('You may not customize this workspace');
  });

  it('offers Retry when the collections cannot be read', async () => {
    render({ 'GET /api/collections': () => apiError(403, 'FORBIDDEN') });
    expect(await screen.findByRole('button', { name: /try again|retry/i })).toBeVisible();
  });
});

describe('deriveKey', () => {
  it.each([
    ['Order letter', 'order-letter'],
    ['  Résumé (v2)! ', 'resume-v2'],
    ['2026 — Statement', 'statement'],
    ['請求書', ''],
    [`a${' b'.repeat(60)}`, `a${'-b'.repeat(31)}`],
  ])('%s', (name, key) => {
    expect(deriveKey(name)).toBe(key);
  });
});
